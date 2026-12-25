//! A place's smoke in the picture: a fog region over the place whose cells
//! rest at what the worker measured, and another for its steam while there is
//! any, which is white. The worker spreads them over the regions' cells a few
//! times a second, the bridge sends what is new, and the renderer eases from
//! one to the next.

use std::{
    ffi::c_void,
    sync::Arc,
    time::{Duration, Instant},
};

use csharp_engine_abi::*;
use flow_smoke::{Drawn, Readings, Shows};
use render_model::{EnvironmentOp, FogCells, FogFieldDescriptor, FogRegionDescriptor, RenderDiff};
use voxel_pockets::Pockets;

use super::{smoke::MIST_HIDES, space::Area, RuntimeVoxelPlaceBridge};
use crate::{operation_diagnostics::serve, CsharpEngineServicesError};

/// Simulated seconds from one picture to the next.
const APART: f64 = 0.25;
/// Seconds the renderer takes from one to the next: a little longer, so that
/// it is still on its way when a picture is late.
const EASE: f32 = 0.3;
/// Metres: finer cells than this show nothing more of a coarse smoke.
const FINEST: f64 = 0.1;
const HIDES: f32 = 8.7;
const GREY: f32 = 0.6;
const NOISE_SCALE: f32 = 1.5;
const NOISE_STRENGTH: f32 = 0.4;
const SETTLE_SECONDS: f32 = 3.0;
/// Steam is white, in smaller billows than smoke.
const WHITE: f32 = 0.95;
const STEAM_NOISE_SCALE: f32 = 0.4;
const STEAM_NOISE_STRENGTH: f32 = 0.9;
/// Grams of it in a cubic metre that a picture never quite comes to: a wall of
/// white has no billows and hides the puffs in it.
const STEAM_THICKEST: f32 = 4.0;
/// What the id of the region for steam has over that for smoke, which puts it
/// past all the product's: where there are more than are drawn, it goes first.
const STEAM_REGION: u32 = 1 << 31;

/// What a place shows, each with a region of its own.
const SHOWN: [Shows; 2] = [Shows::Smoke, Shows::Mist];

/// The voxels along a cell's side, the cells, and what is in them.
type Cells = (usize, [u32; 3], Arc<FogCells>);

/// What the worker last drew.
#[derive(Debug, Clone, Default)]
pub(super) struct Picture {
    /// By [`SHOWN`]; none while there is nothing to see of it.
    drawn: [Option<Cells>; 2],
    pub(super) spent: Duration,
}

impl Picture {
    pub(super) fn cells(&self) -> u32 {
        let drawn = self.drawn.iter().flatten();
        (drawn.map(|(_, cells, _)| cells.iter().product::<u32>())).sum()
    }
}

/// The worker's side of it.
#[derive(Debug, Default)]
pub(super) struct Drawing {
    per: Option<usize>,
    /// When the next picture is due.
    due: f64,
    last: Picture,
}

impl Drawing {
    pub(super) fn draw_on(&mut self, per: Option<usize>) {
        *self = Self {
            per,
            ..Self::default()
        };
    }

    /// Worker seconds for a simulated one.
    pub(super) fn load(&self) -> f64 {
        self.last.spent.as_secs_f64() / APART
    }

    /// The smoke at `time`, drawn anew if that is due, and a last time as it
    /// comes to rest.
    pub(super) fn picture(
        &mut self,
        readings: &Readings,
        pockets: &Pockets,
        time: f64,
        rests: bool,
    ) -> Picture {
        if let (Some(per), true) = (self.per, rests || time >= self.due) {
            let started = Instant::now();
            let drawn = |shows| {
                let Drawn { cells, mut values } = readings.drawn(pockets, per, shows)?;
                if shows == Shows::Mist {
                    for [.., grams] in &mut values {
                        *grams = STEAM_THICKEST * (1.0 - (-*grams / STEAM_THICKEST).exp());
                    }
                }
                let cells = cells.map(|along| along as u32);
                Some((per, cells, Arc::new(FogCells(values))))
            };
            self.last = Picture {
                drawn: SHOWN.map(drawn),
                spent: started.elapsed(),
            };
            self.due = time + APART;
        }
        self.last.clone()
    }
}

/// The bridge's side: what is asked for, and what of it the scene has.
pub(super) struct Shown {
    fog_region: u32,
    look: NativeSmokeLook,
    /// By [`SHOWN`].
    sent: [Option<(FogRegionDescriptor, Arc<FogCells>)>; 2],
}

impl Shown {
    /// The fog regions it leaves in the scene.
    pub(super) fn taken(&self) -> impl Iterator<Item = u32> + '_ {
        let sent = SHOWN.into_iter().zip(&self.sent);
        sent.filter(|(_, sent)| sent.is_some())
            .map(|(shows, _)| self.id(shows))
    }

    fn id(&self, shows: Shows) -> u32 {
        match shows {
            Shows::Smoke => self.fog_region,
            Shows::Mist => self.fog_region | STEAM_REGION,
        }
    }

    /// The region over a place whose cells are `side` metres.
    fn region(
        &self,
        shows: Shows,
        corner: [f64; 3],
        side: f64,
        cells: [u32; 3],
    ) -> FogRegionDescriptor {
        let look = &self.look;
        let or = |given: f32, usual: f32| if given == 0.0 { usual } else { given };
        let vec3 = |value: NativeVec3| [value.x, value.y, value.z];
        let half = cells.map(|along| f64::from(along) * side * 0.5);
        let smoke = FogRegionDescriptor {
            center: [0, 1, 2].map(|axis| (corner[axis] + half[axis]) as f32),
            half_extents: half.map(|half| half as f32),
            yaw_degrees: 0.0,
            // A little over, so that rounding makes no cell more.
            cell_size: (side * 1.0001) as f32,
            density: or(look.hides, HIDES),
            albedo: match vec3(look.albedo) {
                [0.0, 0.0, 0.0] => [GREY; 3],
                albedo => albedo,
            },
            emission: vec3(look.emission),
            edge: 0.0,
            noise_scale: or(look.noise_scale, NOISE_SCALE),
            noise_strength: or(look.noise_strength, NOISE_STRENGTH).clamp(0.0, 1.0),
            current: [0.0; 3],
            settle_seconds: or(look.settle_seconds, SETTLE_SECONDS),
        };
        match shows {
            Shows::Smoke => smoke,
            Shows::Mist => FogRegionDescriptor {
                density: MIST_HIDES as f32,
                albedo: [WHITE; 3],
                emission: [0.0; 3],
                noise_scale: STEAM_NOISE_SCALE,
                noise_strength: STEAM_NOISE_STRENGTH,
                ..smoke
            },
        }
    }
}

/// The voxels a side of the cells to draw on: `cell_size` metres, or the
/// finest, and as many as one region holds.
fn voxels_a_side(area: &Area, cell_size: f32) -> usize {
    let voxels = area.size.map(|along| along * area.subdivide);
    let wanted = match f64::from(cell_size) {
        size if size > 0.0 => (size / area.fine()).round(),
        _ => (FINEST / area.fine()).ceil(),
    };
    let fits = |per: usize| {
        let cells = Drawn::cells(voxels, per);
        cells
            .iter()
            .all(|&along| along <= FogRegionDescriptor::MAX_CELLS_PER_AXIS as usize)
            && cells.iter().product::<usize>() <= FogRegionDescriptor::MAX_CELLS as usize
    };
    (wanted.max(1.0) as usize..)
        .find(|per| fits(*per))
        .expect("one cell fits")
}

impl RuntimeVoxelPlaceBridge {
    fn show_smoke(
        &mut self,
        request: &NativeSmokeShowRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let per = voxels_a_side(&self.place(request.place)?.area, request.cell_size);
        self.smoke(request.place, |_, _, changes| {
            changes.drawn_on = Some(Some(per));
            Ok(())
        })?;
        let place = self
            .places
            .get_mut(&request.place.value)
            .expect("found above");
        let was = place.shown.take();
        let same = |was: &Shown| was.fog_region == request.fog_region;
        if let Some(was) = was.as_ref().filter(|was| !same(was)) {
            self.gone.extend(was.taken());
        }
        place.shown = Some(Shown {
            fog_region: request.fog_region,
            look: request.look,
            sent: was.filter(same).map(|was| was.sent).unwrap_or_default(),
        });
        Ok(())
    }

    fn hide_smoke(
        &mut self,
        place: NativeVoxelPlaceHandle,
    ) -> Result<(), CsharpEngineServicesError> {
        self.place(place)?;
        let held = self.places.get_mut(&place.value).expect("found above");
        if let Some(shown) = held.shown.take() {
            self.gone.extend(shown.taken());
            self.smoke(place, |_, _, changes| {
                changes.drawn_on = Some(None);
                Ok(())
            })?;
        }
        Ok(())
    }

    /// What this call changed of the smoke in the scene.
    pub(crate) fn take_drawing(&mut self) -> Vec<RenderDiff> {
        let mut ops = Vec::new();
        let mut gone = std::mem::take(&mut self.gone);
        let corners: Vec<_> = (self.places.values())
            .map(|place| place.shown.as_ref().and_then(|_| self.corner(place).ok()))
            .collect();
        for (place, corner) in self.places.values_mut().zip(corners) {
            let (Some(shown), Some(corner)) = (&mut place.shown, corner) else {
                continue;
            };
            let picture = place.smoke.of().map(|smoke| &smoke.picture);
            for (at, shows) in SHOWN.into_iter().enumerate() {
                let id = shown.id(shows);
                let drawn = picture.and_then(|picture| picture.drawn[at].as_ref());
                let Some((per, cells, rest)) = drawn else {
                    gone.extend(shown.sent[at].take().map(|_| id));
                    continue;
                };
                let side = *per as f64 * place.area.fine();
                let region = shown.region(shows, corner, side, *cells);
                let sent = shown.sent[at].as_ref();
                if sent.is_none_or(|(sent, _)| *sent != region) {
                    ops.push(EnvironmentOp::SetFogRegion { id, region });
                }
                if sent.is_none_or(|(_, sent)| !Arc::ptr_eq(sent, rest)) {
                    let field = FogFieldDescriptor {
                        cells: *cells,
                        ease_seconds: EASE,
                        rest: rest.clone(),
                    };
                    ops.push(EnvironmentOp::SetFogField { id, field });
                }
                shown.sent[at] = Some((region, rest.clone()));
            }
        }
        let gone = gone.into_iter().flat_map(|id| {
            [
                EnvironmentOp::RemoveFogField { id },
                EnvironmentOp::RemoveFogRegion { id },
            ]
        });
        (gone.chain(ops)).map(RenderDiff::Environment).collect()
    }
}

pub(super) unsafe extern "C" fn show(
    context: *mut c_void,
    request: *const NativeSmokeShowRequest,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        error,
        |bridge: &mut RuntimeVoxelPlaceBridge| bridge.show_smoke(&*request),
    )
}

pub(super) unsafe extern "C" fn hide(
    context: *mut c_void,
    place: NativeVoxelPlaceHandle,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        error,
        |bridge: &mut RuntimeVoxelPlaceBridge| bridge.hide_smoke(place),
    )
}
