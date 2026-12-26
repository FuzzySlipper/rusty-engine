//! From a `voxel_model` as the Voxel Lab writes it to what a game opens. All
//! that can be wrong with a model is found here.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use serde::Deserialize;

use super::{CellLook, CubeObject, ObjectBody, ObjectHinge, ObjectLamp, Stands};

/// The most cells along a side.
const LONGEST: u32 = 256;
/// Metres across a cell of a model that does not say.
const DEFAULT_CUBE: f64 = 0.0625;
/// The part of a mark that names none.
const BODY: &str = "body";
const MOST_TURNS: u16 = 3;
const MOST_VARIANT: u16 = 8191;
/// Newton metre seconds a radian: a small door swings out in a second or two.
const DEFAULT_DRAG: f32 = 0.05;
/// Degrees across a lamp's cone.
const DEFAULT_ANGLE: f32 = 60.0;
const DEFAULT_REACH: f32 = 6.0;
const DEFAULT_CANDELA: f32 = 20.0;

/// The Engine has a byte for the part of a cell.
const MOST_GLUES: usize = 255;

/// A model of the lab. What only the lab reads is left out.
#[derive(Debug, Clone, Deserialize)]
struct Model {
    id: String,
    cube: Option<f64>,
    /// East, south, up, as all three numbers here.
    size: [u32; 3],
    min: Option<[f32; 3]>,
    #[serde(default)]
    stands: Stands,
    legend: BTreeMap<String, Entry>,
    layers: Vec<Layer>,
    #[serde(default)]
    parts: BTreeMap<String, Part>,
    #[serde(default)]
    lamps: BTreeMap<String, Lamp>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
enum Entry {
    Surface(String),
    Whole(Mark),
}

#[derive(Debug, Clone, Deserialize)]
struct Mark {
    surface: String,
    part: Option<String>,
    #[serde(default)]
    held: bool,
    #[serde(default)]
    turn: u16,
    #[serde(default)]
    variant: u16,
}

#[derive(Debug, Clone, Deserialize)]
struct Layer {
    #[serde(default = "once")]
    times: u32,
    rows: Vec<String>,
}

fn once() -> u32 {
    1
}

#[derive(Debug, Clone, Default, Deserialize)]
struct Part {
    pivot: Option<[f32; 3]>,
    parent: Option<String>,
    joint: Option<Joint>,
}

/// To its parent.
#[derive(Debug, Clone, Deserialize)]
#[serde(
    untagged,
    expecting = "a joint is `glued`, `loose`, { glue: 0 to 1 } or { hinge: east, south or up, from, to, drag }"
)]
enum Joint {
    Named(JointName),
    Glue(Glue),
    Hinge(Hinge),
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Glue {
    glue: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
enum JointName {
    Glued,
    Loose,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Hinge {
    hinge: HingeAxis,
    #[serde(default)]
    from: f32,
    to: f32,
    drag: Option<f32>,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
enum HingeAxis {
    East,
    South,
    Up,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Lamp {
    at: Option<[f32; 3]>,
    color: Option<String>,
    candela: Option<f32>,
    reach: Option<f32>,
    aim: Option<[f32; 3]>,
    angle: Option<f32>,
    marks: Vec<String>,
    #[serde(default)]
    spent: BTreeMap<String, String>,
}

/// What became of a model.
#[derive(Debug, Clone, PartialEq)]
pub struct PackedModel {
    pub id: String,
    /// None with an error.
    pub object: Option<CubeObject>,
    pub errors: Vec<String>,
    /// What a game can show, but hardly means.
    pub warnings: Vec<String>,
}

/// Every `voxel_model` of a definitions file: a model, or a list with models
/// among other definitions. An error is one of the file itself.
pub fn pack(text: &str) -> Result<Vec<PackedModel>, String> {
    let file: serde_json::Value = serde_json::from_str(text).map_err(|error| error.to_string())?;
    let definitions = match file {
        serde_json::Value::Array(list) => list,
        one => vec![one],
    };
    let models = (definitions.into_iter()).filter(|definition| definition["type"] == "voxel_model");
    Ok(models.map(pack_one).collect())
}

fn pack_one(definition: serde_json::Value) -> PackedModel {
    let id = definition["id"].as_str().unwrap_or_default().to_owned();
    let model: Model = match serde_path_to_error::deserialize(definition) {
        Ok(model) => model,
        Err(error) => {
            return PackedModel {
                id,
                object: None,
                errors: vec![error.to_string()],
                warnings: Vec::new(),
            }
        }
    };
    let mut told = Told::default();
    let object = Packing::new(&model, &mut told).and_then(|packing| packing.object(&mut told));
    PackedModel {
        id,
        object: object.filter(|_| told.errors.is_empty()),
        errors: told.errors,
        warnings: told.warnings,
    }
}

#[derive(Default)]
struct Told {
    errors: Vec<String>,
    warnings: Vec<String>,
}

impl Told {
    fn error(&mut self, error: impl Into<String>) {
        self.errors.push(error.into());
    }

    fn warn(&mut self, warning: impl Into<String>) {
        self.warnings.push(warning.into());
    }
}

/// East, south, up to the Engine's x, y, z.
fn engine<T: Copy>([east, south, up]: [T; 3]) -> [T; 3] {
    [east, up, south]
}

/// How a part is joined to the rest.
#[derive(Clone, Copy, PartialEq)]
enum Joined {
    Glued,
    Loose,
    Hinged,
}

struct Packing<'a> {
    model: &'a Model,
    /// x, y, z.
    size: [u32; 3],
    /// Its first cell, from the origin.
    corner: [i32; 3],
    /// The look of every cell from 1, or 0.
    cells: Vec<u32>,
    marks: Vec<(String, Mark)>,
}

impl<'a> Packing<'a> {
    fn new(model: &'a Model, told: &mut Told) -> Option<Self> {
        let named = |id: &str| {
            !id.is_empty()
                && (id.chars())
                    .all(|letter| letter.is_ascii_alphanumeric() || "_-".contains(letter))
        };
        if !named(&model.id) {
            told.error("a model's `id` names its file: letters, digits, `_` and `-`");
        }
        let cube = model.cube.unwrap_or(DEFAULT_CUBE);
        if !(cube.is_finite() && cube > 0.0) {
            told.error(format!("`cube` is {cube} metres"));
        }
        let size = engine(model.size);
        if size.iter().any(|edge| !(1..=LONGEST).contains(edge)) {
            told.error(format!(
                "`size` is {:?}: a side has 1 to {LONGEST} cubes",
                model.size
            ));
            return None;
        }
        let min = model.min.unwrap_or_else(|| {
            let half = |edge: u32| -((edge / 2) as f32);
            [half(model.size[0]), half(model.size[1]), 0.0]
        });
        if min.iter().any(|at| at.fract() != 0.0) {
            told.error(format!("`min` is {min:?}: whole cubes from the origin"));
        }
        let mut marks = Vec::new();
        for (mark, entry) in &model.legend {
            if mark.chars().count() != 1 || mark == "." || mark == " " {
                told.error(format!(
                    "`legend` has the mark `{mark}`: one letter, and not `.`"
                ));
            }
            let entry = match entry.clone() {
                Entry::Whole(entry) => entry,
                Entry::Surface(surface) => Mark {
                    surface,
                    part: None,
                    held: false,
                    turn: 0,
                    variant: 0,
                },
            };
            if entry.surface.is_empty() {
                told.error(format!("the mark `{mark}` has no surface"));
            }
            if entry.turn > MOST_TURNS || entry.variant > MOST_VARIANT {
                told.error(format!(
                    "the mark `{mark}` has turn {} and variant {}: at most {MOST_TURNS} and {MOST_VARIANT}",
                    entry.turn, entry.variant
                ));
            }
            marks.push((mark.clone(), entry));
        }
        let mut packing = Self {
            model,
            size,
            corner: engine(min).map(|at| at as i32),
            cells: Vec::new(),
            marks,
        };
        packing.lay(told);
        if packing.cells.iter().all(|&look| look == 0) {
            told.error("it has no cube");
            return None;
        }
        Some(packing)
    }

    fn lay(&mut self, told: &mut Told) {
        let [width, height, depth] = self.size;
        let looks: HashMap<char, u32> = (self.marks.iter().zip(1..))
            .filter_map(|((mark, _), look)| Some((mark.chars().next()?, look)))
            .collect();
        self.cells = vec![0; (width * height * depth) as usize];
        let mut unknown = BTreeSet::new();
        let (mut level, mut short) = (0, false);
        for layer in &self.model.layers {
            short |= layer.rows.len() < depth as usize;
            for (z, row) in layer.rows.iter().enumerate() {
                let length = row.chars().count();
                short |= length < width as usize;
                if length > width as usize || z >= depth as usize {
                    told.error(format!(
                        "the layer from {level} up goes past the size, {} by {} cubes",
                        width, depth
                    ));
                    return;
                }
                for (x, mark) in row.chars().enumerate() {
                    let look = match looks.get(&mark) {
                        Some(&look) => look,
                        None if mark == '.' || mark == ' ' => continue,
                        None => {
                            unknown.insert(mark);
                            continue;
                        }
                    };
                    for y in level..(level + layer.times).min(height) {
                        let at = self.index([x as u32, y, z as u32]);
                        self.cells[at] = look;
                    }
                }
            }
            level += layer.times;
        }
        if !unknown.is_empty() {
            told.error(format!("no legend for the marks {unknown:?}"));
        }
        if level > height {
            told.error(format!("{level} layers in a model {height} cubes high"));
        }
        if level < height || short {
            told.warn("its layers or rows are fewer than its size: what is not there is empty");
        }
    }

    fn index(&self, [x, y, z]: [u32; 3]) -> usize {
        (x + self.size[0] * (y + self.size[1] * z)) as usize
    }

    fn place(&self, index: usize) -> [u32; 3] {
        let (index, [width, height, _]) = (index as u32, self.size);
        [
            index % width,
            index / width % height,
            index / (width * height),
        ]
    }

    fn part_of(&self, look: u32) -> &str {
        let mark = &self.marks[look as usize - 1].1;
        mark.part.as_deref().unwrap_or(BODY)
    }

    fn joined(&self, part: &str) -> Joined {
        match self.model.parts.get(part).map(|part| &part.joint) {
            Some(Some(Joint::Named(JointName::Loose))) => Joined::Loose,
            Some(Some(Joint::Hinge(_))) => Joined::Hinged,
            _ => Joined::Glued,
        }
    }

    /// The part a part's motion or hinge hangs on.
    fn parent(&self, part: &str) -> &str {
        let part = self.model.parts.get(part);
        part.and_then(|part| part.parent.as_deref()).unwrap_or(BODY)
    }

    /// The sets of cells that are the object's bodies, with the part each is:
    /// what is glued, then the hinged parts, then every loose piece.
    fn bodies(&self, told: &mut Told) -> Vec<(String, Vec<usize>)> {
        let parts: BTreeSet<&str> = (self.cells.iter())
            .filter(|&&look| look > 0)
            .map(|&look| self.part_of(look))
            .collect();
        let of = |keep: &dyn Fn(&str) -> bool| -> Vec<usize> {
            let cells = self.cells.iter().enumerate();
            cells
                .filter(|&(_, &look)| look > 0 && keep(self.part_of(look)))
                .map(|(at, _)| at)
                .collect()
        };
        let mut bodies = Vec::new();
        let whole = of(&|part| self.joined(part) == Joined::Glued);
        if !whole.is_empty() {
            let pieces = self.pieces(&whole);
            if pieces.len() > 1 {
                let small = pieces.iter().skip(1).min_by_key(|piece| piece.len());
                let at = self.said(small.expect("another piece")[0]);
                told.error(format!(
                    "it is {} pieces that do not touch by a cube's side, one of them at {at:?}: \
                     give what lies by itself a part with the joint `loose`",
                    pieces.len()
                ));
            }
            bodies.push((String::new(), whole));
        }
        for part in (parts.iter()).filter(|part| self.joined(part) == Joined::Hinged) {
            let cells = of(&|other| other == *part);
            if self.pieces(&cells).len() > 1 {
                told.error(format!("the hinged part `{part}` is in several pieces"));
            }
            bodies.push(((*part).to_owned(), cells));
        }
        for part in (parts.iter()).filter(|part| self.joined(part) == Joined::Loose) {
            for piece in self.pieces(&of(&|other| other == *part)) {
                bodies.push(((*part).to_owned(), piece));
            }
        }
        bodies
    }

    /// A cell as the lab counts: east, south, up from the origin.
    fn said(&self, index: usize) -> [i32; 3] {
        let at = self.place(index);
        let at: [i32; 3] = std::array::from_fn(|axis| at[axis] as i32 + self.corner[axis]);
        [at[0], at[2], at[1]]
    }

    /// The pieces that hang together by sides of cells, the largest first.
    fn pieces(&self, cells: &[usize]) -> Vec<Vec<usize>> {
        let mut left: BTreeSet<usize> = cells.iter().copied().collect();
        let mut pieces = Vec::new();
        while let Some(first) = left.pop_first() {
            let (mut piece, mut next) = (vec![first], vec![first]);
            while let Some(at) = next.pop() {
                let place = self.place(at);
                for axis in 0..3 {
                    for step in [-1, 1] {
                        let mut beside = place.map(i64::from);
                        beside[axis] += step;
                        if beside[axis] < 0 || beside[axis] >= i64::from(self.size[axis]) {
                            continue;
                        }
                        let beside = self.index(beside.map(|at| at as u32));
                        if left.remove(&beside) {
                            piece.push(beside);
                            next.push(beside);
                        }
                    }
                }
            }
            piece.sort_unstable();
            pieces.push(piece);
        }
        pieces.sort_by_key(|piece| std::cmp::Reverse(piece.len()));
        pieces
    }

    fn object(&self, told: &mut Told) -> Option<CubeObject> {
        for (part, spec) in &self.model.parts {
            let used = |(_, mark): &(String, Mark)| mark.part.as_deref().unwrap_or(BODY) == part;
            // Parts that only group others for the lab's motions have no cube.
            if spec.joint.is_some() && !self.marks.iter().any(used) {
                told.error(format!(
                    "no mark is of the part `{part}`, which has a joint"
                ));
            }
        }
        if self
            .model
            .parts
            .get(BODY)
            .is_some_and(|body| body.joint.is_some())
        {
            told.error(format!(
                "the others are joined to `{BODY}`: it has no joint of its own"
            ));
        }
        let bodies = self.bodies(told);
        let (glues, glued) = self.glues(told);
        let mut surfaces: Vec<String> = Vec::new();
        let looks = (self.marks.iter())
            .map(|(_, mark)| {
                let known = surfaces.iter().position(|known| *known == mark.surface);
                let surface = known.unwrap_or_else(|| {
                    surfaces.push(mark.surface.clone());
                    surfaces.len() - 1
                });
                let part = mark.part.as_deref().unwrap_or(BODY);
                CellLook {
                    surface: surface as u16,
                    state: mark.variant << 2 | mark.turn,
                    part: glued.get(part).copied().unwrap_or(0),
                    held: mark.held,
                }
            })
            .collect();
        self.check_hold(&bodies, told);
        let hinges: Vec<_> = (bodies.iter())
            .map(|(part, _)| self.hinge(part, &bodies, told))
            .collect();
        let lamps = (self.model.lamps.iter())
            .filter_map(|(name, lamp)| self.lamp(name, lamp, &bodies, told))
            .collect();
        Some(CubeObject {
            id: self.model.id.clone(),
            cell_size: self.model.cube.unwrap_or(DEFAULT_CUBE),
            stands: self.model.stands,
            surfaces,
            looks,
            glues,
            bodies: (bodies.iter().zip(hinges))
                .map(|((part, cells), hinge)| self.cropped(part, cells, hinge))
                .collect(),
            lamps,
        })
    }

    /// The strength of each glued part with a weaker glue, and its number.
    fn glues(&self, told: &mut Told) -> (Vec<f32>, HashMap<&str, u16>) {
        let (mut glues, mut numbers) = (Vec::new(), HashMap::new());
        for (name, part) in &self.model.parts {
            let Some(Joint::Glue(Glue { glue })) = part.joint else {
                continue;
            };
            if !(0.0..=1.0).contains(&glue) {
                told.error(format!("the part `{name}` has glue {glue}: 0 to 1"));
            }
            glues.push(glue);
            numbers.insert(name.as_str(), glues.len() as u16);
        }
        if glues.len() > MOST_GLUES {
            told.error(format!(
                "{} parts have a glue of their own: {MOST_GLUES} at most",
                glues.len()
            ));
        }
        (glues, numbers)
    }

    /// What holds it, or what it stands on.
    fn check_hold(&self, bodies: &[(String, Vec<usize>)], told: &mut Told) {
        let Some((_, whole)) = bodies.first() else {
            return;
        };
        let held = |&&at: &&usize| self.marks[self.cells[at] as usize - 1].1.held;
        let holds: Vec<usize> = whole.iter().filter(held).copied().collect();
        if (bodies.iter().skip(1)).any(|(_, cells)| cells.iter().any(|at| held(&at))) {
            told.error("a cube of a loose or a hinged part is `held`: only the first body is");
        }
        // Whether a cell lies against what the origin lies on.
        let (axis, side, on) = match self.model.stands {
            Stands::Floor => (1, 0, "the floor, at `up` 0"),
            Stands::Wall => (2, 0, "the wall, at `south` 0"),
            Stands::Ceiling => (1, 1, "the ceiling, at `up` 0"),
        };
        let against = |at: usize| self.place(at)[axis] as i32 + self.corner[axis] + side == 0;
        if holds.is_empty() {
            match self.model.stands {
                Stands::Floor => self.check_stand(whole, told),
                _ => told.warn("no cube is `held`: it falls as soon as it is placed loose"),
            }
        } else if !holds.iter().any(|&at| against(at)) {
            told.error(format!("no `held` cube lies against {on}"));
        }
    }

    /// Whether what stands free stands on its feet.
    fn check_stand(&self, whole: &[usize], told: &mut Told) {
        let lowest = whole.iter().map(|&at| self.place(at)[1]).min();
        let lowest = lowest.expect("a body has cells");
        let above = lowest as i32 + self.corner[1];
        if above != 0 {
            let where_ = if above > 0 { "above" } else { "below" };
            told.warn(format!(
                "its lowest cube is {} {where_} the floor it is put on",
                above.abs()
            ));
        }
        // Its middle, were it of one material, over the ground it covers.
        let feet: Vec<[f64; 2]> = (whole.iter())
            .map(|&at| self.place(at))
            .filter(|at| at[1] == lowest)
            .flat_map(|[x, _, z]| {
                [[0, 0], [1, 0], [0, 1], [1, 1]].map(|[a, b]| [f64::from(x + a), f64::from(z + b)])
            })
            .collect();
        let mut middle = [0.0; 2];
        for at in whole.iter().map(|&at| self.place(at)) {
            middle[0] += (f64::from(at[0]) + 0.5) / whole.len() as f64;
            middle[1] += (f64::from(at[2]) + 0.5) / whole.len() as f64;
        }
        let past = past_the_edge(&feet, middle);
        if past > 0.0 {
            told.warn(format!(
                "were it of one material it would tip over: its middle is {past:.1} cubes past its feet"
            ));
        }
    }

    fn hinge(
        &self,
        part: &str,
        bodies: &[(String, Vec<usize>)],
        told: &mut Told,
    ) -> Option<ObjectHinge> {
        let spec = self.model.parts.get(part)?;
        let Some(Joint::Hinge(hinge)) = &spec.joint else {
            return None;
        };
        let Some(pivot) = spec.pivot else {
            told.error(format!("the hinged part `{part}` has no `pivot`"));
            return None;
        };
        let parent = self.parent(part);
        let glued = self.joined(parent) == Joined::Glued;
        let on = (bodies.iter()).position(|(name, _)| {
            if glued {
                name.is_empty()
            } else {
                name == parent
            }
        });
        let Some(on) = on.filter(|_| parent != part) else {
            told.error(format!(
                "the hinged part `{part}` hangs on `{parent}`, which has no cube"
            ));
            return None;
        };
        let valid = |angle: f32| (-180.0..=180.0).contains(&angle);
        if !(valid(hinge.from) && valid(hinge.to) && hinge.from <= 0.0 && hinge.to >= 0.0) {
            told.error(format!(
                "the hinge of `{part}` goes from {} to {} degrees: 0, as it is drawn, lies \
                 between them, and neither is past 180",
                hinge.from, hinge.to
            ));
        }
        let drag = hinge.drag.unwrap_or(DEFAULT_DRAG);
        if !(drag.is_finite() && drag >= 0.0) {
            told.error(format!("the hinge of `{part}` has a drag of {drag}"));
        }
        Some(ObjectHinge {
            on: on as u32,
            pivot: engine(pivot),
            axis: match hinge.hinge {
                HingeAxis::East => [1.0, 0.0, 0.0],
                HingeAxis::South => [0.0, 0.0, 1.0],
                HingeAxis::Up => [0.0, 1.0, 0.0],
            },
            from: hinge.from,
            to: hinge.to,
            drag,
        })
    }

    fn look_of(&self, mark: &str) -> Option<u32> {
        let at = self.marks.iter().position(|(known, _)| known == mark)?;
        Some(at as u32 + 1)
    }

    fn lamp(
        &self,
        name: &str,
        lamp: &Lamp,
        bodies: &[(String, Vec<usize>)],
        told: &mut Told,
    ) -> Option<ObjectLamp> {
        let mut look = |mark: &String| {
            let look = self.look_of(mark);
            if look.is_none() {
                told.error(format!(
                    "the lamp `{name}` names the mark `{mark}`, which the legend lacks"
                ));
            }
            look
        };
        let looks: Vec<u32> = lamp.marks.iter().filter_map(&mut look).collect();
        let spent: Vec<[u32; 2]> = (lamp.spent.iter())
            .filter_map(|(from, to)| Some([look(from)?, look(to)?]))
            .collect();
        let shines = |at: &&usize| looks.contains(&self.cells[**at]);
        let body = (bodies.iter()).position(|(_, cells)| cells.iter().any(|at| shines(&at)));
        let Some(body) = body else {
            told.error(format!(
                "no cube of the lamp `{name}` shines: see its `marks`"
            ));
            return None;
        };
        let cells: Vec<[u32; 3]> = (bodies[body].1.iter().filter(shines))
            .map(|&at| self.place(at))
            .collect();
        let middle = std::array::from_fn(|axis| {
            let sum: f32 = cells.iter().map(|at| at[axis] as f32 + 0.5).sum();
            sum / cells.len() as f32 + self.corner[axis] as f32
        });
        let color = lamp.color.as_deref().unwrap_or("#ffd9a0");
        let Some(color) = linear(color) else {
            told.error(format!(
                "the lamp `{name}` has the colour `{color}`, not `#rrggbb`"
            ));
            return None;
        };
        let candela = lamp.candela.unwrap_or(DEFAULT_CANDELA);
        let reach = lamp.reach.unwrap_or(DEFAULT_REACH);
        let angle = lamp.angle.unwrap_or(DEFAULT_ANGLE);
        if !(candela.is_finite() && candela > 0.0 && reach.is_finite() && reach > 0.0) {
            told.error(format!(
                "the lamp `{name}` shines with {candela} candela over {reach} metres"
            ));
        }
        if lamp.aim.is_some() && !(angle > 0.0 && angle < 180.0) {
            told.error(format!("the lamp `{name}` has a cone of {angle} degrees"));
        }
        let aim = lamp.aim.map(|aim| {
            let aim = engine(aim);
            let length = aim.iter().map(|part| part * part).sum::<f32>().sqrt();
            aim.map(|part| part / length)
        });
        if aim.is_some_and(|aim| aim.iter().any(|part| !part.is_finite())) {
            told.error(format!("the lamp `{name}` has no way in its `aim`"));
        }
        Some(ObjectLamp {
            name: name.to_owned(),
            body: body as u32,
            at: lamp.at.map_or(middle, engine),
            color,
            candela,
            reach,
            aim,
            angle: if aim.is_some() { angle } else { 0.0 },
            looks,
            spent,
        })
    }

    /// A body's own grid, no larger than its cells need.
    fn cropped(&self, part: &str, cells: &[usize], hinge: Option<ObjectHinge>) -> ObjectBody {
        let (mut low, mut high) = ([u32::MAX; 3], [0; 3]);
        for at in cells.iter().map(|&at| self.place(at)) {
            for axis in 0..3 {
                low[axis] = low[axis].min(at[axis]);
                high[axis] = high[axis].max(at[axis] + 1);
            }
        }
        let own: BTreeSet<usize> = cells.iter().copied().collect();
        let mut runs: Vec<[u32; 2]> = Vec::new();
        for z in low[2]..high[2] {
            for y in low[1]..high[1] {
                for x in low[0]..high[0] {
                    let at = self.index([x, y, z]);
                    let look = if own.contains(&at) { self.cells[at] } else { 0 };
                    match runs.last_mut() {
                        Some([count, last]) if *last == look => *count += 1,
                        _ => runs.push([1, look]),
                    }
                }
            }
        }
        ObjectBody {
            part: part.to_owned(),
            size: std::array::from_fn(|axis| high[axis] - low[axis]),
            corner: std::array::from_fn(|axis| low[axis] as i32 + self.corner[axis]),
            runs,
            hinge,
        }
    }
}

/// How far `point` is past the hull of `points`; 0 or less inside.
fn past_the_edge(points: &[[f64; 2]], point: [f64; 2]) -> f64 {
    let hull = hull(points);
    let edges = (0..hull.len()).map(|at| (hull[at], hull[(at + 1) % hull.len()]));
    edges
        .map(|(a, b)| {
            let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
            // The hull goes round to the left: its outside is on the right.
            ((point[0] - a[0]) * dy - (point[1] - a[1]) * dx) / dx.hypot(dy)
        })
        .fold(f64::NEG_INFINITY, f64::max)
}

/// The corners of the hull of some points, turning left.
fn hull(points: &[[f64; 2]]) -> Vec<[f64; 2]> {
    let mut points = points.to_vec();
    points.sort_by(|a, b| a[0].total_cmp(&b[0]).then(a[1].total_cmp(&b[1])));
    points.dedup();
    let half = |points: &mut dyn Iterator<Item = [f64; 2]>| {
        let mut side: Vec<[f64; 2]> = Vec::new();
        for next in points {
            while let [.., a, b] = side[..] {
                let left = (b[0] - a[0]) * (next[1] - a[1]) - (b[1] - a[1]) * (next[0] - a[0]);
                if left > 0.0 {
                    break;
                }
                side.pop();
            }
            side.push(next);
        }
        side.pop();
        side
    };
    let mut hull = half(&mut points.iter().copied());
    hull.extend(half(&mut points.iter().rev().copied()));
    hull
}

/// `#rrggbb` as linear light.
fn linear(color: &str) -> Option<[f32; 3]> {
    let digits = color.strip_prefix('#').filter(|digits| digits.len() == 6)?;
    let value = u32::from_str_radix(digits, 16).ok()?;
    Some([16, 8, 0].map(|shift| {
        let part = (value >> shift & 255) as f32 / 255.0;
        match part <= 0.04045 {
            true => part / 12.92,
            false => ((part + 0.055) / 1.055).powf(2.4),
        }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cube_object::read;

    fn model(more: &str) -> String {
        format!(
            r##"{{ "type": "voxel_model", "id": "chest", "surfaces": "home", "cube": 0.05,
                "size": [3, 2, 3],
                "legend": {{ "w": "oak", "l": {{ "surface": "oak", "part": "lid", "turn": 1, "variant": 2 }},
                    "g": "glow", "d": "dull" }},
                "layers": [{{ "times": 2, "rows": ["www", "wgw"] }}, {{ "rows": ["lll", "lll"] }}],
                "parts": {{ "lid": {{ "pivot": [0, -1, 2], "joint": {{ "hinge": "east", "from": 0, "to": 100 }} }} }}
                {more} }}"##
        )
    }

    fn one(text: &str) -> PackedModel {
        pack(text).expect("a file").remove(0)
    }

    #[test]
    fn a_model_is_packed_and_read_back_with_its_lid_a_body_of_its_own() {
        let lamp = r##", "lamps": { "eye": { "marks": ["g"], "color": "#ffffff", "spent": { "g": "d" } } }"##;
        let packed = one(&model(lamp));
        assert_eq!((packed.errors, packed.warnings), (vec![], vec![]));
        let object = packed.object.expect("no error");
        let file = serde_json::to_vec(&object).expect("a file");
        assert_eq!(read(&file).expect("its object"), object);

        assert_eq!(object.surfaces, ["dull", "glow", "oak"]);
        let [chest, lid] = &object.bodies[..] else {
            panic!("{:?}", object.bodies);
        };
        assert_eq!((chest.size, chest.corner), ([3, 2, 2], [-1, 0, -1]));
        assert_eq!((lid.size, lid.corner), ([3, 1, 2], [-1, 2, -1]));
        let hinge = lid.hinge.as_ref().expect("a hinge");
        assert_eq!((hinge.on, hinge.pivot), (0, [0.0, 2.0, -1.0]));
        let looks: Vec<_> = lid
            .cells()
            .map(|look| &object.looks[look as usize - 1])
            .collect();
        assert!(looks.len() == 6 && looks.iter().all(|look| look.state == 2 << 2 | 1));
        assert_eq!(chest.cells().filter(|&look| look > 0).count(), 12);

        let lamp = &object.lamps[0];
        assert_eq!((lamp.at, lamp.color), ([0.5, 1.0, 0.5], [1.0; 3]));
        let named = |look: u32| &object.surfaces[object.looks[look as usize - 1].surface as usize];
        assert_eq!(
            (named(lamp.looks[0]), named(lamp.spent[0][1])),
            (&"glow".into(), &"dull".into())
        );
    }

    #[test]
    fn what_lies_loose_is_a_body_for_every_piece_of_it() {
        let packed = one(
            r#"{ "type": "voxel_model", "id": "shelf", "size": [5, 1, 2], "stands": "wall", "min": [-2, 0, 0],
                "legend": { "w": { "surface": "oak", "held": true }, "b": { "surface": "paper", "part": "books" } },
                "layers": [{ "rows": ["wwwww"] }, { "rows": ["b.b.b"] }],
                "parts": { "books": { "joint": "loose" } } }"#,
        );
        assert_eq!((packed.errors, packed.warnings), (vec![], vec![]));
        let object = packed.object.expect("no error");
        let parts: Vec<_> = object
            .bodies
            .iter()
            .map(|body| body.part.as_str())
            .collect();
        assert_eq!(parts, ["", "books", "books", "books"]);
        assert_eq!(object.stands, Stands::Wall);
    }

    #[test]
    fn what_is_wrong_with_a_model_is_said() {
        let error = |text: &str| one(text).errors.join("; ");
        let of = |rows: &str, more: &str| {
            error(&format!(
                r#"{{ "type": "voxel_model", "id": "x", "size": [3, 1, 1], "legend": {{ "w": "oak",
                    "h": {{ "surface": "oak", "held": true }} }},
                    "layers": [{{ "rows": ["{rows}"] }}] {more} }}"#
            ))
        };
        assert!(of("w.w", "").contains("2 pieces that do not touch"));
        assert!(of("wqw", "").contains("no legend for the marks {'q'}"));
        assert!(of("wwww", "").contains("goes past the size"));
        assert!(of("...", "").contains("no cube"));
        let empty = |joint: &str| of("www", &format!(r#", "parts": {{ "lid": {joint} }}"#));
        assert!(empty(r#"{ "joint": "loose" }"#).contains("no mark is of the part `lid`"));
        assert_eq!(empty("{}"), "", "it groups others for the lab");
        assert!(of("whw", r#", "stands": "wall", "min": [0, 1, 0]"#).contains("against the wall"));
        assert!(of("www", r#", "lamps": { "a": { "marks": ["z"] } }"#).contains("the legend lacks"));
        let part = |joint: &str| {
            error(&format!(
                r#"{{ "type": "voxel_model", "id": "x", "size": [1, 1, 2],
                    "legend": {{ "w": "oak", "l": {{ "surface": "oak", "part": "lid" }} }},
                    "layers": [{{ "rows": ["w"] }}, {{ "rows": ["l"] }}],
                    "parts": {{ "lid": {{ "joint": {joint} }} }} }}"#
            ))
        };
        assert!(part(r#"{ "hinge": "up", "to": 9 }"#).contains("no `pivot`"));
        assert!(part(r#"{ "glue": 4 }"#).contains("glue 4: 0 to 1"));
        assert!(part(r#"{ "hinge": "up", "to": 9, "glue": 1 }"#).contains("a joint is `glued`"));
        assert_eq!(part(r#"{ "glue": 0.5 }"#), "");
        assert!(of("www", r#", "parts": { "body": { "joint": "loose" } }"#)
            .contains("no joint of its own"));
        assert!(error(r#"{ "type": "voxel_model", "id": "x" }"#).contains("size"));
        assert_eq!(
            pack(r#"[{ "type": "surface_set", "id": "x" }]"#),
            Ok(vec![])
        );
    }

    #[test]
    fn a_model_that_tips_or_floats_is_warned_about() {
        let warned = |up: &str, rows: &str| {
            one(&format!(
                r#"{{ "type": "voxel_model", "id": "x", "size": [5, 1, 2], "min": [0, 0, {up}],
                    "legend": {{ "w": "oak" }}, "layers": [{{ "rows": ["w...."] }}, {{ "rows": ["{rows}"] }}] }}"#
            ))
            .warnings
            .join("; ")
        };
        assert!(
            warned("0", "wwwww").contains("1.2 cubes past its feet"),
            "{}",
            warned("0", "wwwww")
        );
        assert_eq!(warned("0", "w...."), "");
        assert!(warned("2", "w....").contains("2 above the floor"));
    }
}
