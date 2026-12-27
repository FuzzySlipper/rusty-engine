//! Weather the hills shape (`docs/weather.md`): a day of rain that comes over
//! the town's land from the west, after a clear night.

use std::sync::Arc;

use render_model::{WeatherCells, WeatherLevel, WeatherMapDescriptor};
use svc_weather::{Brings, Fair, Front, Ground, Land, Map, Point, Weather, Window};

use crate::land;

/// Metres a cell of each level.
const CELLS: [f64; 2] = [512.0, 2048.0];

/// How far west of the town the middle of the thunderstorms is.
pub const STORM_OFF: f64 = 15_000.0;

pub struct Hills {
    fair: Fair,
    fronts: Vec<Front>,
    ground: Ground,
}

impl Hills {
    /// Its rain, or with `thunder` a line of storms in the west that stands 15
    /// kilometres off at three in the afternoon.
    pub fn new(valley_fog: f64, thunder: bool) -> Self {
        const SIDE: usize = 120;
        let from = -(SIDE as f64) * CELLS[0] / 2.0;
        let height = (0..SIDE * SIDE).map(|index| {
            let at = |own: usize, part: f64| (from + (own as f64 + part) * CELLS[0]) as f32;
            let parts = [0.2, 0.5, 0.8];
            let sum: f32 = (parts.iter())
                .flat_map(|x| {
                    parts.map(|z| land::ground(at(index % SIDE, *x), at(index / SIDE, z)))
                })
                .sum();
            sum / 9.0
        });
        let land = Land {
            corner: [from; 2],
            cell: CELLS[0],
            size: [SIDE; 2],
            height: height.collect(),
        };
        // Over the town at three in the afternoon.
        let points = (0..=30).map(|hour| {
            let grown =
                (f64::from(hour) / 6.0).min(1.0) * ((30.0 - f64::from(hour)) / 8.0).min(1.0);
            Point {
                at: [
                    (f64::from(hour) - 15.0) * 6000.0,
                    f64::from(hour) * 200.0 - 3000.0,
                ],
                strength: grown,
            }
        });
        let front = Front {
            brings: Brings {
                cover: 0.95,
                kind: 0.6,
                base: 1000.0,
                top: 4500.0,
                darkness: 0.6,
                high: 0.6,
                rain: 5.0,
                gust: 7.0,
                warmth: -4.0,
                ..Brings::default()
            },
            radius: 16_000.0,
            core: 0.6,
            born: 0.0,
            step: 1.0,
            points: points.collect(),
        };
        let fronts = if thunder {
            (0..5)
                .map(|at| {
                    let along = f64::from(at) - 2.0;
                    let point = |hour: u32| Point {
                        at: [
                            (f64::from(hour) - 15.0) * 6000.0 - STORM_OFF - 900.0 * along * along,
                            along * 9_000.0,
                        ],
                        strength: 1.0,
                    };
                    Front {
                        brings: Brings {
                            cover: 0.9,
                            kind: 2.0,
                            base: 1100.0,
                            top: 9500.0 - 900.0 * along.abs(),
                            darkness: 0.7,
                            rain: 6.0,
                            ..Brings::default()
                        },
                        radius: 6_500.0,
                        core: 0.5,
                        born: 0.0,
                        step: 1.0,
                        points: (0..=30).map(point).collect(),
                    }
                })
                .collect()
        } else {
            vec![front]
        };
        Self {
            fair: Fair {
                valley_fog,
                ..Fair::default()
            },
            fronts,
            ground: Ground::new(&land),
        }
    }

    /// The map about `eye` from `hours`, at presentation second `from`, to
    /// `length` hours on, `seconds` later.
    pub fn map(
        &self,
        eye: [f64; 2],
        hours: f64,
        length: f64,
        from: f64,
        seconds: f64,
    ) -> WeatherMapDescriptor {
        let windows = CELLS.map(|cell| Window::about(eye, WeatherCells::SIDE, cell, 16));
        let weather = Weather {
            fair: &self.fair,
            fronts: &self.fronts,
            ground: Some(&self.ground),
        };
        let maps = windows.map(|window| {
            [hours, hours + length].map(|hours| Map::new(&weather, window, hours, None))
        });
        let cells =
            WeatherCells::new([0, 1].map(|level: usize| [&maps[level][0], &maps[level][1]]));
        WeatherMapDescriptor {
            levels: windows.map(|window| WeatherLevel::new(&window, [0.0; 2])),
            cells: Arc::new(cells),
            ground: 0.0,
            from,
            to: from + seconds,
            fog_color: [0.5; 3],
        }
    }
}
