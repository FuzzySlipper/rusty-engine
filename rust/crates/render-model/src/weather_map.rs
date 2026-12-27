//! The weather over the land, as it is drawn: what the clouds, the ground fog
//! and the wet ground are read from where a scene has it. The service that
//! works it out (`svc-weather`) says what each cell holds.

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use svc_weather::{Cell, Map, Window};

/// Where and when a [`WeatherCells`] is.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WeatherMapDescriptor {
    /// The finer level, then the wider.
    pub levels: [WeatherLevel; WeatherCells::LEVELS],
    pub cells: Arc<WeatherCells>,
    /// The height of the world's zero in the scene, which the cells' heights
    /// are above.
    pub ground: f32,
    /// The presentation seconds of the cells' two weathers. Between them the
    /// first goes over into the second, and after them the second stays.
    pub from: f64,
    pub to: f64,
    /// The linear colour of the ground fog where the scene has no distance
    /// fog, whose colour it takes otherwise.
    pub fog_color: [f32; 3],
}

impl WeatherMapDescriptor {
    /// How far the first weather has gone over into the second.
    pub fn gone_over(&self, time: f64) -> f32 {
        if time >= self.to {
            1.0
        } else {
            ((time - self.from) / (self.to - self.from)).max(0.0) as f32
        }
    }

    /// Between which heights in the scene the cloud stands over the cell at
    /// `place` (x, z) at presentation second `time`: its base and its top.
    pub fn cloud_over(&self, place: [f32; 2], time: f64) -> [f32; 2] {
        let last = WeatherCells::SIDE - 1;
        let in_level = |level: &WeatherLevel| {
            [0, 1].map(|axis| ((place[axis] - level.corner[axis]) / level.cell).floor())
        };
        let within = |cell: &f32| (0.0..=last as f32).contains(cell);
        let level = usize::from(!in_level(&self.levels[0]).iter().all(within));
        let [x, z] = in_level(&self.levels[level]).map(|cell| (cell.max(0.0) as usize).min(last));
        let over = self.gone_over(time);
        [WeatherField::Base, WeatherField::Top].map(|field| {
            let cells = (level * WeatherField::COUNT + field as usize) * WeatherCells::SIDE;
            let word = self.cells.words[(cells + z) * WeatherCells::SIDE + x];
            let [from, to] = [word & 0xffff, word >> 16].map(|part| part as f32 / 65_535.0);
            let [lowest, span] = WeatherField::RANGES[field as usize];
            self.ground + lowest + span * (from + (to - from) * over)
        })
    }
}

/// One square of cells.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WeatherLevel {
    /// Its low corner in the scene (x, z).
    pub corner: [f32; 2],
    /// Metres a cell.
    pub cell: f32,
}

impl WeatherLevel {
    /// Of a window over the world, whose zero stands `zero` in the scene
    /// (x, z).
    pub fn new(window: &Window, zero: [f64; 2]) -> Self {
        let corner = window.from();
        Self {
            corner: [0, 1].map(|axis| (corner[axis] + zero[axis]) as f32),
            cell: window.cell as f32,
        }
    }
}

/// What a cell holds, by its place in the row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(usize)]
pub enum WeatherField {
    /// Share of the sky low cloud covers.
    Cover,
    /// 0 a sheet, 1 heaped, 2 towering.
    Kind,
    /// Metres above the world's zero.
    Base,
    Top,
    /// How dark the cloud is underneath.
    Darkness,
    /// Cover of high ice.
    High,
    /// How hard it rains, 0 to 1.
    Rain,
    /// How wet the ground is.
    Wet,
    /// Extinction a metre at the ground, and the height above the world's
    /// zero the fog reaches.
    Fog,
    FogTop,
}

impl WeatherField {
    pub const COUNT: usize = 10;
    /// What a word can say of each field: from the first by the second's
    /// 65,535 parts (`weather_map.wgsl` `weather_unpacked`).
    pub const RANGES: [[f32; 2]; Self::COUNT] = {
        const SHARE: [f32; 2] = [0.0, 1.0];
        const HEIGHT: [f32; 2] = [-2000.0, 16_384.0];
        [
            SHARE,
            [0.0, 2.0],
            HEIGHT,
            HEIGHT,
            SHARE,
            SHARE,
            SHARE,
            SHARE,
            [0.0, 0.25],
            HEIGHT,
        ]
    };
}

/// Two weathers of every cell. A word holds a field at both, in 65,535ths of
/// its range: a level's cells for one field after another, a row along x after
/// another.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WeatherCells {
    #[serde(with = "crate::packed")]
    pub words: Vec<u32>,
    pub reach: WeatherReach,
    /// The milliseconds a worker took over them.
    pub worked_ms: f32,
}

/// The most and the least of the cells.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WeatherReach {
    /// The lowest base and the highest top of any cloud; equal without.
    pub base: f32,
    pub top: f32,
    pub rain: f32,
    pub wet: f32,
    /// The highest top of any ground fog; None without.
    pub fog_top: Option<f32>,
}

impl PartialEq for WeatherCells {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self, other) || self.words == other.words
    }
}

impl WeatherCells {
    pub const LEVELS: usize = 2;
    /// Cells a side of a level.
    pub const SIDE: usize = 160;
    pub const WORDS: usize = Self::LEVELS * WeatherField::COUNT * Self::SIDE * Self::SIDE;

    /// Of the maps of each level at the first weather and at the second.
    pub fn new(maps: [[&Map; 2]; Self::LEVELS]) -> Self {
        const CELLS: usize = WeatherCells::SIDE * WeatherCells::SIDE;
        let mut words = vec![0; Self::WORDS];
        let mut reach = WeatherReach {
            base: f32::INFINITY,
            top: f32::NEG_INFINITY,
            ..WeatherReach::default()
        };
        let (levels, _) = words.as_chunks_mut::<{ WeatherField::COUNT * CELLS }>();
        for (level, words) in levels.iter_mut().enumerate() {
            for cell in 0..CELLS {
                let [first, second] = maps[level].map(|map| fields(&map.cells[cell]));
                for field in 0..WeatherField::COUNT {
                    let [lowest, span] = WeatherField::RANGES[field];
                    let [low, high] = [first, second].map(|of| {
                        (((of[field] - lowest) / span).clamp(0.0, 1.0) * 65_535.0).round() as u32
                    });
                    words[field * CELLS + cell] = low | high << 16;
                }
                reach.take(&first);
                reach.take(&second);
            }
        }
        if reach.base > reach.top {
            (reach.base, reach.top) = (0.0, 0.0);
        }
        Self {
            words,
            reach,
            worked_ms: 0.0,
        }
    }
}

/// Rain so hard, in millimetres an hour, draws two thirds as hard as any can.
const HARD_RAIN: f32 = 5.0;

/// By `WeatherField`.
fn fields(cell: &Cell) -> [f32; WeatherField::COUNT] {
    [
        cell.cover,
        cell.kind,
        cell.base,
        cell.top,
        cell.darkness,
        cell.high,
        1.0 - (-cell.rain / HARD_RAIN).exp(),
        cell.wet,
        cell.fog,
        cell.fog_top,
    ]
}

impl WeatherReach {
    fn take(&mut self, cell: &[f32; WeatherField::COUNT]) {
        let of = |field: WeatherField| cell[field as usize];
        if of(WeatherField::Cover) > 0.0 {
            self.base = self.base.min(of(WeatherField::Base));
            self.top = self.top.max(of(WeatherField::Top));
        }
        self.rain = self.rain.max(of(WeatherField::Rain));
        self.wet = self.wet.max(of(WeatherField::Wet));
        if of(WeatherField::Fog) > 0.0 {
            let top = of(WeatherField::FogTop);
            self.fog_top = Some(self.fog_top.map_or(top, |highest| highest.max(top)));
        }
    }
}
