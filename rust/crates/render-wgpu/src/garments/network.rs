//! NeDO's learned optimizer as compute kernels: its weights packed for the
//! GPU and the WGSL that evaluates it (#12207, an experiment).
//!
//! The network, its weights and the energies `garments.wgsl` differentiates
//! are those of NeDO (Jingyu Zhou, Chenyang Zhou, Junjie Cao, Miles Macklin,
//! Anka He Chen; <https://github.com/zhojyu/nedo>, commit 7fdfb8c), licensed
//! under the Apache License, Version 2.0 (`LICENSE-nedo`). The kernels were written for this
//! renderer; the weight file is `nedo-web-sim`'s conversion of the 2026-12-08
//! checkpoint (<https://github.com/scottstts/NeDO-Web-Sim>, Apache 2.0) and
//! is not in this repository.
//!
//! For each vertex: nine features (its gradient, the last iteration's, its
//! last update) to 96 channels, the mean of its neighbours' channels, one
//! residual block of 384, then a direction. The channels' mean over the
//! garment moves the garment's step scale.

use std::fmt::Write;

/// Channels, and vec4s of them.
pub(super) const WIDTH: usize = 96;
pub(super) const LANES: usize = WIDTH / 4;
const HIDDEN: usize = 4 * WIDTH;
/// Lanes that share a vertex's update.
pub(super) const PARTS: usize = 8;

/// The tensors in file order: name, outputs, inputs (1 for a vector).
const TENSORS: [(&str, usize, usize); 24] = [
    ("encoder.0.w", WIDTH, 9),
    ("encoder.0.b", WIDTH, 1),
    ("encoder.2.w", WIDTH, WIDTH),
    ("encoder.2.b", WIDTH, 1),
    ("norm1.w", WIDTH, 1),
    ("norm1.b", WIDTH, 1),
    ("project.w", WIDTH, WIDTH),
    ("project.b", WIDTH, 1),
    ("norm2.w", WIDTH, 1),
    ("norm2.b", WIDTH, 1),
    ("mlp.0.w", HIDDEN, WIDTH),
    ("mlp.0.b", HIDDEN, 1),
    ("mlp.2.w", WIDTH, HIDDEN),
    ("mlp.2.b", WIDTH, 1),
    ("out.w", WIDTH, 1),
    ("out.b", WIDTH, 1),
    ("direction.0.w", WIDTH, WIDTH),
    ("direction.0.b", WIDTH, 1),
    ("direction.2.w", 3, WIDTH),
    ("direction.2.b", 3, 1),
    ("scale.0.w", WIDTH, WIDTH),
    ("scale.0.b", WIDTH, 1),
    ("scale.2.w", 3, WIDTH),
    ("scale.2.b", 3, 1),
];

/// The weight file's header, before its half floats.
const HEADER_BYTES: usize = 32;

/// The weights as the kernels read them: 4x4 blocks (columns are inputs) of
/// halves, block rows of outputs; and the biases, four to a row.
pub(super) struct Packed {
    pub blocks: Vec<[f32; 16]>,
    pub biases: Vec<[f32; 4]>,
}

/// Where each layer starts in `Packed::blocks` and `Packed::biases`.
#[derive(Clone, Copy, Default)]
struct Layer {
    blocks: usize,
    biases: usize,
}

#[derive(Clone, Copy, Default)]
struct Layers {
    encoder0: Layer,
    encoder2: Layer,
    /// Its scale in `blocks`' place: rows of `biases`.
    norm1: Layer,
    project: Layer,
    mlp0: Layer,
    mlp2: Layer,
    direction0: Layer,
    direction2: Layer,
    scale0: Layer,
    scale2: Layer,
}

struct Tensors(Vec<Vec<f32>>);

impl Tensors {
    fn named(&self, name: &str) -> &[f32] {
        let at = TENSORS
            .iter()
            .position(|(tensor, _, _)| *tensor == name)
            .expect("a tensor of the network");
        &self.0[at]
    }
}

impl Packed {
    /// The weights of a `.nedw` file of half floats.
    pub fn read(bytes: &[u8]) -> Result<(Self, String), String> {
        let floats: usize = TENSORS.iter().map(|(_, o, i)| o * i).sum();
        let payload = bytes
            .get(HEADER_BYTES..HEADER_BYTES + floats * 2)
            .ok_or_else(|| format!("{} bytes is not the network's weights", bytes.len()))?;
        let mut values = payload
            .as_chunks::<2>()
            .0
            .iter()
            .map(|half| half::f16::from_le_bytes([half[0], half[1]]).to_f32());
        let tensors = Tensors(
            TENSORS
                .iter()
                .map(|(_, o, i)| values.by_ref().take(o * i).collect())
                .collect(),
        );
        let mut packed = Self {
            blocks: Vec::new(),
            biases: Vec::new(),
        };
        // A layer norm's scale and shift before a layer go into its weights.
        let layers = Layers {
            encoder0: packed.layer(&tensors, "encoder.0", 9, None),
            encoder2: packed.layer(&tensors, "encoder.2", WIDTH, None),
            norm1: Layer {
                blocks: packed.rows(tensors.named("norm1.w")),
                biases: packed.rows(tensors.named("norm1.b")),
            },
            project: packed.layer(&tensors, "project", WIDTH, None),
            mlp0: packed.layer(&tensors, "mlp.0", WIDTH, Some("norm2")),
            mlp2: packed.layer(&tensors, "mlp.2", HIDDEN, None),
            direction0: packed.layer(&tensors, "direction.0", WIDTH, Some("out")),
            direction2: packed.layer(&tensors, "direction.2", WIDTH, None),
            scale0: packed.layer(&tensors, "scale.0", WIDTH, Some("out")),
            scale2: packed.layer(&tensors, "scale.2", WIDTH, None),
        };
        let shader = layers.kernels();
        Ok((packed, shader))
    }

    fn rows(&mut self, values: &[f32]) -> usize {
        let first = self.biases.len();
        for four in values.chunks(4) {
            let mut row = [0.0; 4];
            row[..four.len()].copy_from_slice(four);
            self.biases.push(row);
        }
        first
    }

    fn layer(&mut self, tensors: &Tensors, name: &str, inputs: usize, norm: Option<&str>) -> Layer {
        let weights = tensors.named(&format!("{name}.w"));
        let outputs = weights.len() / inputs;
        let mut biases = tensors.named(&format!("{name}.b")).to_vec();
        let scale = norm.map(|norm| tensors.named(&format!("{norm}.w")));
        if let Some(norm) = norm {
            let shift = tensors.named(&format!("{norm}.b"));
            for (output, bias) in biases.iter_mut().enumerate() {
                *bias += (0..inputs)
                    .map(|input| weights[output * inputs + input] * shift[input])
                    .sum::<f32>();
            }
        }
        let first = self.blocks.len();
        let at = |output: usize, input: usize| {
            if output < outputs && input < inputs {
                weights[output * inputs + input] * scale.map_or(1.0, |scale| scale[input])
            } else {
                0.0
            }
        };
        let (rows, columns) = (outputs.div_ceil(4), inputs.div_ceil(4));
        let mut block = |row: usize, column: usize| {
            let mut block = [0.0; 16];
            for input in 0..4 {
                for output in 0..4 {
                    block[input * 4 + output] = at(row * 4 + output, column * 4 + input);
                }
            }
            self.blocks.push(block);
        };
        if inputs == HIDDEN {
            for column in 0..columns {
                for row in 0..rows {
                    block(row, column);
                }
            }
        } else {
            for row in 0..rows {
                for column in 0..columns {
                    block(row, column);
                }
            }
        }
        Layer {
            blocks: first,
            biases: self.rows(&biases),
        }
    }
}

/// `let {to}{n} = bias + weights * {from}` for `outputs` rows of `inputs`
/// blocks, written out: a loop over a private array is slow on some drivers.
/// Four products are summed as halves, the fours as floats.
fn linear(to: &str, from: &str, layer: Layer, outputs: usize, inputs: usize) -> String {
    let mut text = String::new();
    for output in 0..outputs {
        let _ = write!(
            text,
            "    let {to}{output} = biases[{}u]",
            layer.biases + output
        );
        for four in (0..inputs).collect::<Vec<_>>().chunks(4) {
            let products: Vec<String> = four
                .iter()
                .map(|input| {
                    let block = layer.blocks + output * inputs + input;
                    format!("weights[{block}u] * {from}{input}")
                })
                .collect();
            let _ = write!(text, " + vec4<f32>({})", products.join(" + "));
        }
        text.push_str(";\n");
    }
    text
}

/// Row `row` of a layer of 24 blocks to a row, over `x0` to `x23`.
fn row_of(layer: Layer) -> String {
    let mut text = format!("biases[{}u + row]", layer.biases);
    for four in (0..LANES).collect::<Vec<_>>().chunks(4) {
        let products: Vec<String> = four
            .iter()
            .map(|input| {
                format!(
                    "weights[{}u + row * {LANES}u] * x{input}",
                    layer.blocks + input
                )
            })
            .collect();
        let _ = write!(text, " + vec4<f32>({})", products.join(" + "));
    }
    text
}

/// `text` for each of the 24 rows, its `#` the row.
fn each(text: &str) -> String {
    (0..LANES)
        .map(|row| format!("    {}\n", text.replace('#', &row.to_string())))
        .collect()
}

fn sum(text: &str) -> String {
    (0..LANES)
        .map(|row| text.replace('#', &row.to_string()))
        .collect::<Vec<_>>()
        .join(" + ")
}

/// `{to}{n}`: `{from}{n}` with no mean and unit variance over the channels.
fn normalize(to: &str, from: &str) -> String {
    let mean = sum(&format!("{from}#"));
    let square = sum(&format!("({from}# - {to}m) * ({from}# - {to}m)"));
    format!(
        "    let {to}m = vec4<f32>(dot({mean}, vec4<f32>(1.0)) / {WIDTH}.0);\n    \
         let {to}s = 1.0 / sqrt(dot({square}, vec4<f32>(1.0)) / {WIDTH}.0 + 1e-5);\n{}",
        each(&format!("let {to}# = ({from}# - {to}m) * {to}s;"))
    )
}

impl Layers {
    /// `garments.wgsl`'s network functions.
    fn kernels(&self) -> String {
        let halves = |to: &str, from: &str| each(&format!("let {to}# = vec4<h>({from}#);"));
        let mut text = String::new();
        // Features to channels, kept for the residual, and normalized for
        // the neighbours to read.
        let _ = write!(
            text,
            "fn encode_vertex(vertex: u32, x0: vec4<h>, x1: vec4<h>, x2: vec4<h>) {{\n{}{}{}{}{}{}}}\n",
            linear("a", "x", self.encoder0, LANES, 3),
            each("let s# = vec4<h>(silu(a#));"),
            linear("b", "s", self.encoder2, LANES, LANES),
            each(&format!("hidden[vertex * {}u + #u] = vec4<h>(b#);", 2 * LANES)),
            normalize("n", "b"),
            (0..LANES)
                .map(|row| format!(
                    "    hidden[vertex * {}u + {}u] = vec4<h>(n{row} * biases[{}u] + biases[{}u]);\n",
                    2 * LANES,
                    LANES + row,
                    self.norm1.blocks + row,
                    self.norm1.biases + row,
                ))
                .collect::<String>(),
        );
        // The neighbours' mean, the residual block and the direction; the
        // channels go to `pool_alone`.
        let _ = write!(
            text,
            "fn update_vertex_alone(vertex: u32, first: u32, end: u32, lane: u32, counted: f32) -> vec3<f32> {{\n{}    \
             for (var at = first; at < end; at += 1u) {{\n    let near = rest[at] * {}u + {LANES}u;\n{}    }}\n    \
             let share = 1.0 / f32(end - first);\n{}{}{}{}{}{}    \
             for (var row = 0u; row < {}u; row += 1u) {{\n    \
             let into = {}u + row * {LANES}u;\n    let onto = {}u + row * {LANES}u;\n    \
             let t = vec4<h>(gelu(biases[{}u + row]",
            each("var m# = vec4<f32>(0.0);"),
            2 * LANES,
            each("m# += vec4<f32>(hidden[near + #u]);"),
            each("let p# = vec4<h>(m# * share);"),
            linear("q", "p", self.project, LANES, LANES),
            each(&format!("let r# = q# + vec4<f32>(hidden[vertex * {}u + #u]);", 2 * LANES)),
            normalize("n", "r"),
            halves("x", "n"),
            each("var y# = vec4<f32>(0.0);"),
            HIDDEN / 4,
            self.mlp0.blocks,
            self.mlp2.blocks,
            self.mlp0.biases,
        );
        for four in (0..LANES).collect::<Vec<_>>().chunks(4) {
            let products: Vec<String> = four
                .iter()
                .map(|row| format!("weights[into + {row}u] * x{row}"))
                .collect();
            let _ = write!(text, " + vec4<f32>({})", products.join(" + "));
        }
        let _ = write!(
            text,
            "));\n{}    }}\n{}{}{}{}{}{}{}    return tanh(d0.xyz);\n}}\n",
            each("y# += vec4<f32>(weights[onto + #u] * t);"),
            (0..LANES)
                .map(|row| format!(
                    "    let o{row} = r{row} + y{row} + biases[{}u];\n",
                    self.mlp2.biases + row
                ))
                .collect::<String>(),
            normalize("z", "o"),
            each("pool_alone[lane][#] = vec4<h>(z# * counted);"),
            halves("k", "z"),
            linear("e", "k", self.direction0, LANES, LANES),
            each("let g# = vec4<h>(silu(e#));"),
            linear("d", "g", self.direction2, 1, LANES),
        );
        // The same with a vertex shared by `PARTS` lanes: each works out its
        // rows of a layer and leaves them in the workgroup's memory for the
        // rest. A vertex to a lane reads each weight once for 64 vertices, but
        // is one long chain of work, and a garment or two have too few
        // vertices to keep a GPU busy meanwhile.
        let read = |from: &str| each(&format!("let x# = vec4<h>({from}[seat][#]);"));
        let rows = |of: &str, body: &str| {
            format!(
                "    for (var row = part * {of}u; row < (part + 1u) * {of}u; row += 1u) {{\n{body}    }}\n"
            )
        };
        let share = (LANES / PARTS).to_string();
        let barrier = "    workgroupBarrier();\n";
        let kept = 2 * LANES;
        let body = [
            rows(
                &share,
                &format!(
                    "    var mean = vec4<f32>(0.0);\n    \
                     for (var at = first; at < end; at += 1u) {{\n    \
                     mean += vec4<f32>(hidden[rest[at] * {kept}u + {LANES}u + row]);\n    }}\n    \
                     rows_a[seat][row] = mean / f32(end - first);\n"
                ),
            ),
            barrier.to_owned(),
            read("rows_a"),
            rows(
                &share,
                &format!(
                    "    rows_b[seat][row] = vec4<f32>(hidden[vertex * {kept}u + row]) + {};\n",
                    row_of(self.project)
                ),
            ),
            barrier.to_owned(),
            each("let r# = rows_b[seat][#];"),
            normalize("n", "r"),
            each("let y# = vec4<h>(n#);"),
            rows(
                &(HIDDEN / 4 / PARTS).to_string(),
                &format!(
                    "    inner[seat][row] = vec4<h>(gelu({}));\n",
                    row_of(self.mlp0).replace("* x", "* y")
                ),
            ),
            barrier.to_owned(),
            rows(
                &share,
                &format!(
                    "    var out = rows_b[seat][row] + biases[{}u + row];\n    \
                     for (var at = 0u; at < {}u; at += 4u) {{\n    \
                     let into = {}u + at * {LANES}u + row;\n    \
                     out += vec4<f32>(weights[into] * inner[seat][at] \
                     + weights[into + {LANES}u] * inner[seat][at + 1u] \
                     + weights[into + {}u] * inner[seat][at + 2u] \
                     + weights[into + {}u] * inner[seat][at + 3u]);\n    }}\n    \
                     rows_a[seat][row] = out;\n",
                    self.mlp2.biases,
                    HIDDEN / 4,
                    self.mlp2.blocks,
                    2 * LANES,
                    3 * LANES,
                ),
            ),
            barrier.to_owned(),
            each("let o# = rows_a[seat][#];"),
            normalize("z", "o"),
            each("let k# = vec4<h>(z#);"),
            format!(
                "    if part == 0u {{\n{}    }}\n",
                each("pool[seat][#] = z# * counted;")
            ),
            rows(
                &share,
                &format!(
                    "    rows_b[seat][row] = silu({});\n",
                    row_of(self.direction0).replace("* x", "* k")
                ),
            ),
            barrier.to_owned(),
            each("let g# = vec4<h>(rows_b[seat][#]);"),
            linear("d", "g", self.direction2, 1, LANES),
        ]
        .concat();
        let _ = write!(
            text,
            "const PARTS: u32 = {PARTS}u;\n\
             fn update_vertex(vertex: u32, seat: u32, part: u32, first: u32, end: u32, counted: f32) \
             -> vec3<f32> {{\n{body}    return tanh(d0.xyz);\n}}\n",
        );
        let _ = write!(
            text,
            "const SCALE0_BLOCKS: u32 = {}u;\nconst SCALE0_BIASES: u32 = {}u;\n\
             const SCALE2_BLOCKS: u32 = {}u;\nconst SCALE2_BIASES: u32 = {}u;\n",
            self.scale0.blocks, self.scale0.biases, self.scale2.blocks, self.scale2.biases,
        );
        text
    }
}
