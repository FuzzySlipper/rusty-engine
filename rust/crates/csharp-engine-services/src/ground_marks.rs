//! Marks in soft ground (`engine.GroundMarks`, #12376): `svc_ground_marks`
//! keeps them, pressed and read within the product's calls. The shown ones
//! are part of the committed scene: as a call finishes, the tiles it changed
//! go to the renderer.

use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::c_void,
    sync::Arc,
};

use csharp_engine_abi::*;
use render_model::{
    EnvironmentOp, GroundMarksDescriptor, RenderDiff, SoftGroundDescriptor, SOFT_LAYERS,
};
use runtime_diagnostics::RuntimeDiagnosticsSink;
use svc_ground_marks::{
    Grid, Ground, GroundMarks, Mark, Press, Pressed, Shape, Stamp, TileKey, MOST_GROUNDS,
};

use crate::{
    appearance::RuntimeAppearanceBridge,
    composition::borrowed_slice,
    diagnostics::RequestWarnings,
    operation_diagnostics::{serve, BorrowedResult},
    spatial::SpatialCollisionSource,
    CsharpEngineServicesError,
};

/// The most tiles a call works what was laid into them out for.
const SETTLED_A_CALL: usize = 8;
/// The most cells one area may ask for.
const MOST_AREA: u64 = 1 << 24;

fn refused(message: impl Into<String>) -> CsharpEngineServicesError {
    CsharpEngineServicesError::new("CSHARP_GROUND_MARKS", message)
}

struct Marks {
    /// The spatial session the anchor resolves in (0: none, `origin` as given).
    session: u64,
    anchor: core_space::GlobalPosition,
    origin: [f64; 3],
    store: GroundMarks,
    stamps: BTreeMap<u32, Arc<Stamp>>,
    /// The soft grounds from id 1 on, and what is drawn of them, by material.
    grounds: Vec<SoftGroundDescriptor>,
    surfaces: BTreeMap<String, [u8; SOFT_LAYERS]>,
    snow: u8,
    texels_per_metre: f32,
}

impl Marks {
    /// Where the grid's corner stands in the scene now.
    fn placement(&self, spatial: &SpatialCollisionSource) -> [f64; 3] {
        if self.session == 0 {
            return self.origin;
        }
        let origin = spatial
            .world_origin(NativeSpatialSessionHandle {
                value: self.session,
            })
            .unwrap_or(core_space::WorldOrigin::ZERO);
        let cell = origin.cell();
        std::array::from_fn(|axis| {
            (i128::from(self.anchor.cell()[axis]) - i128::from(cell[axis])) as f64
                + self.anchor.offset()[axis]
        })
    }

    fn descriptor(&self, spatial: &SpatialCollisionSource) -> GroundMarksDescriptor {
        GroundMarksDescriptor {
            origin: self.placement(spatial),
            cell_size: self.store.grid().cell_size,
            level_height: self.store.grid().level_height,
            grounds: self.grounds.clone(),
            surfaces: self.surfaces.clone(),
            snow: self.snow,
            texels_per_metre: self.texels_per_metre,
        }
    }
}

/// What of the shown marks the renderer was last told.
#[derive(Default)]
struct Shown {
    marks: Option<u64>,
    sent_marks: Option<u64>,
    sent: Option<GroundMarksDescriptor>,
    tiles: BTreeSet<TileKey>,
}

pub(crate) struct RuntimeGroundMarksBridge {
    spatial: SpatialCollisionSource,
    marks: BTreeMap<u64, Marks>,
    next: u64,
    shown: Shown,
    appearance: Option<*const RuntimeAppearanceBridge>,
    warnings: RequestWarnings,
    borrowed: BorrowedResult,
}

impl RuntimeGroundMarksBridge {
    pub(crate) fn new(spatial: SpatialCollisionSource) -> Self {
        Self {
            spatial,
            marks: BTreeMap::new(),
            next: 1,
            shown: Shown::default(),
            appearance: None,
            warnings: RequestWarnings::default(),
            borrowed: BorrowedResult::default(),
        }
    }

    pub(crate) fn bind_diagnostics_sink(&mut self, sink: RuntimeDiagnosticsSink) {
        self.warnings.bind(sink);
    }

    fn bind_appearance(&mut self, appearance: &RuntimeAppearanceBridge) {
        // The sibling bridge is retained by EngineServiceSet; the pointer is
        // refreshed while assembling the call table and used only during a
        // synchronous callback.
        self.appearance = Some(appearance as *const RuntimeAppearanceBridge);
    }

    /// As a call finishes: works out some of what was laid into the marks,
    /// and says what changed of those the scene shows.
    pub(crate) fn take_drawing(&mut self) -> Vec<RenderDiff> {
        for (handle, marks) in &mut self.marks {
            marks.store.settle(SETTLED_A_CALL);
            if self.shown.marks != Some(*handle) {
                marks.store.pass_over_changes();
            }
        }
        let shown = &mut self.shown;
        let mut ops = Vec::new();
        if shown.sent_marks != shown.marks {
            let gone = std::mem::take(&mut shown.tiles).into_iter();
            ops.extend(gone.map(|id| EnvironmentOp::RemoveMarkTile { id }));
            shown.sent_marks = shown.marks;
            if let Some(marks) = shown.marks.and_then(|handle| self.marks.get_mut(&handle)) {
                marks.store.change_all();
            }
        }
        let marks = shown.marks.and_then(|handle| self.marks.get_mut(&handle));
        let descriptor = marks.as_ref().map(|marks| marks.descriptor(&self.spatial));
        if shown.sent != descriptor {
            ops.push(EnvironmentOp::SetGroundMarks {
                marks: descriptor.clone(),
            });
            shown.sent = descriptor;
        }
        for (id, tile) in marks.map_or(Vec::new(), |marks| marks.store.changes()) {
            match tile {
                Some(tile) => {
                    shown.tiles.insert(id);
                    ops.push(EnvironmentOp::SetMarkTile { id, tile });
                }
                // One that came and went within the call was never sent.
                None if shown.tiles.remove(&id) => ops.push(EnvironmentOp::RemoveMarkTile { id }),
                None => {}
            }
        }
        ops.into_iter().map(RenderDiff::Environment).collect()
    }

    fn live(
        &mut self,
        handle: NativeGroundMarksHandle,
    ) -> Result<&mut Marks, CsharpEngineServicesError> {
        (self.marks.get_mut(&handle.value)).ok_or_else(|| refused("the ground marks do not live"))
    }

    fn create(
        &mut self,
        request: &NativeGroundMarksCreateRequest,
    ) -> Result<NativeGroundMarksHandle, CsharpEngineServicesError> {
        let at = &request.anchor;
        let anchor = core_space::GlobalPosition::new(
            [at.cell_x, at.cell_y, at.cell_z],
            [at.offset_x, at.offset_y, at.offset_z],
        )
        .map_err(|_| refused("the ground marks' anchor must be a finite world position"))?;
        let session = request.session.session;
        if session.value != 0 && self.spatial.world_origin(session).is_none() {
            return Err(refused(
                "the ground marks' anchor names a spatial session that does not live",
            ));
        }
        let or = |value: f32, default: f64| {
            if value > 0.0 {
                f64::from(value)
            } else {
                default
            }
        };
        let default = Grid::default();
        let most_tiles = match request.most_tiles {
            0 => default.most_tiles,
            most => most as usize,
        };
        let value = self.next;
        self.next += 1;
        let marks = Marks {
            session: session.value,
            anchor,
            origin: vector(request.origin),
            store: GroundMarks::new(Grid {
                cell_size: or(request.cell_size, default.cell_size),
                level_height: or(request.level_height, default.level_height),
                most_tiles,
            }),
            stamps: BTreeMap::new(),
            grounds: Vec::new(),
            surfaces: BTreeMap::new(),
            snow: 0,
            texels_per_metre: 0.0,
        };
        if !(marks.origin.iter()).all(|value| value.is_finite())
            || !marks.store.grid().cell_size.is_finite()
        {
            return Err(refused(
                "ground marks stand and are measured in finite metres",
            ));
        }
        self.marks.insert(value, marks);
        Ok(NativeGroundMarksHandle { value })
    }

    fn destroy(&mut self, handle: NativeGroundMarksHandle) {
        self.marks.remove(&handle.value);
        self.hide(handle);
    }

    fn set_grounds(
        &mut self,
        request: &NativeSoftGroundsRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let grounds =
            unsafe { borrowed_slice(request.grounds, request.grounds_len, "soft grounds")? };
        for ground in grounds {
            let color = ground.pressed_color;
            let id = ground.id as usize;
            if !(1..=MOST_GROUNDS).contains(&id) {
                return Err(refused(format!(
                    "a soft ground's id is 1 to {MOST_GROUNDS}, not {id}"
                )));
            }
            let values = [
                ground.depth,
                ground.firm,
                ground.rim,
                ground.slope,
                color.r,
                color.g,
                color.b,
                ground.pressed_roughness,
                ground.water,
            ];
            if !values.iter().all(|value| value.is_finite()) {
                return Err(refused(format!(
                    "soft ground {id} has a value that is not finite"
                )));
            }
        }
        let marks = self.live(request.marks)?;
        for ground in grounds {
            let color = ground.pressed_color;
            let id = ground.id as usize;
            marks.store.set_ground(
                id as u8,
                Ground {
                    rim: ground.rim,
                    slope: ground.slope,
                },
            );
            if marks.grounds.len() < id {
                marks.grounds.resize(id, SoftGroundDescriptor::default());
            }
            marks.grounds[id - 1] = SoftGroundDescriptor {
                depth: ground.depth,
                firm: ground.firm,
                pressed_color: [color.r, color.g, color.b],
                pressed_roughness: ground.pressed_roughness,
                water: ground.water,
            };
        }
        Ok(())
    }

    fn set_surfaces(
        &mut self,
        request: &NativeSoftSurfacesRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let rows =
            unsafe { borrowed_slice(request.surfaces, request.surfaces_len, "soft surfaces")? };
        let appearance = self
            .appearance
            .ok_or_else(|| refused("ground marks have no Engine appearance owner"))?;
        // SAFETY: bind_appearance points at the sibling owner retained by
        // EngineServiceSet; it is only read during this synchronous call.
        let catalog = unsafe { &(*appearance).call.state };
        let snow = u8::try_from(request.snow)
            .ok()
            .filter(|snow| usize::from(*snow) <= MOST_GROUNDS)
            .ok_or_else(|| refused(format!("snow is one of {MOST_GROUNDS} soft grounds")))?;
        let mut surfaces = BTreeMap::new();
        for row in rows {
            let (layer, ground) = (row.layer as usize, row.ground as usize);
            if layer >= SOFT_LAYERS || !(1..=MOST_GROUNDS).contains(&ground) {
                return Err(refused(format!(
                    "a soft surface is one of a material's {SOFT_LAYERS} layers and one of \
                     {MOST_GROUNDS} soft grounds, not layer {layer} and ground {ground}"
                )));
            }
            let id = catalog
                .material_id(row.material.value)
                .ok_or_else(|| refused("a soft surface's material must be live"))?;
            surfaces.entry(id.to_owned()).or_insert([0; SOFT_LAYERS])[layer] = ground as u8;
        }
        let marks = self.live(request.marks)?;
        (marks.surfaces, marks.snow) = (surfaces, snow);
        marks.texels_per_metre = request.texels_per_metre.max(0.0);
        Ok(())
    }

    fn set_stamp(
        &mut self,
        request: &NativeGroundStampRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let relief =
            unsafe { borrowed_slice(request.relief, request.relief_len, "a stamp's relief")? };
        let (across, along) = (request.across as usize, request.along as usize);
        if relief.is_empty() || across.checked_mul(along) != Some(relief.len()) {
            return Err(refused(format!(
                "a stamp {across} by {along} has as many heights, not {}",
                relief.len()
            )));
        }
        let stamp = Arc::new(Stamp {
            across,
            along,
            relief: relief.to_vec(),
        });
        self.live(request.marks)?.stamps.insert(request.id, stamp);
        Ok(())
    }

    fn press(
        &mut self,
        request: &NativeGroundPressesRequest,
    ) -> Result<NativeGroundPressedResult, CsharpEngineServicesError> {
        let presses =
            unsafe { borrowed_slice(request.presses, request.presses_len, "ground presses")? };
        let handle = request.marks.value;
        let spatial = self.spatial.clone();
        let marks = self.live(request.marks)?;
        let placement = marks.placement(&spatial);
        let mut unknown = None;
        let pressed: Vec<NativeGroundPressed> = presses
            .iter()
            .map(|press| {
                let half = [
                    press.half_extents.x,
                    press.half_extents.y,
                    press.half_extents.z,
                ];
                let shape = match press.shape {
                    NativeGroundPressShape::Box => Shape::Box,
                    NativeGroundPressShape::Ellipsoid => Shape::Ellipsoid,
                    NativeGroundPressShape::Cylinder => Shape::Cylinder,
                    NativeGroundPressShape::Capsule => Shape::Capsule,
                    NativeGroundPressShape::Stamp => match marks.stamps.get(&press.stamp) {
                        Some(stamp) => Shape::Stamp(stamp.clone()),
                        None => {
                            unknown = Some(format!("stamp {}", press.stamp));
                            Shape::Box
                        }
                    },
                };
                let within = |point: NativeVec3| {
                    let point = vector(point);
                    std::array::from_fn(|axis| point[axis] - placement[axis])
                };
                let up = [press.normal.x, press.normal.y, press.normal.z];
                let turn = press.rotation;
                let pressed = marks.store.press(&Press {
                    ground: press.ground.min(u32::from(u8::MAX)) as u8,
                    shape,
                    at: within(press.position),
                    from: press.swept.then(|| within(press.from)),
                    turn: [turn.x, turn.y, turn.z, turn.w],
                    half,
                    normal: if up == [0.0; 3] { [0.0, 1.0, 0.0] } else { up },
                    sink: press.sink,
                });
                let known = 1..=marks.grounds.len() as u32;
                if !known.contains(&press.ground) {
                    unknown = Some(format!("soft ground {}", press.ground));
                }
                let Pressed { volume, cells } = pressed.unwrap_or_default();
                NativeGroundPressed {
                    volume: volume as f32,
                    cells,
                }
            })
            .collect();
        if let Some(unknown) = unknown {
            self.warnings
                .warn_for("CSHARP_GROUND_MARKS_PRESS", handle, || {
                    format!("a ground press names {unknown}, which was never set")
                });
        }
        let result = NativeGroundPressedResult {
            pressed: pressed.as_ptr(),
            pressed_len: pressed.len(),
        };
        self.borrowed.hold(pressed);
        Ok(result)
    }

    fn fill(&mut self, request: &NativeGroundFillRequest) -> Result<(), CsharpEngineServicesError> {
        if !request.metres.is_finite() || !(1..=MOST_GROUNDS as u32).contains(&request.ground) {
            return Err(refused(format!(
                "what is laid into marks is finite metres into one of {MOST_GROUNDS} soft \
                 grounds, not {} into ground {}",
                request.metres, request.ground
            )));
        }
        let marks = self.live(request.marks)?;
        (marks.store).fill(request.ground as u8, f64::from(request.metres.max(0.0)));
        Ok(())
    }

    fn sample(
        &mut self,
        request: &NativeGroundMarksSampleRequest,
    ) -> Result<NativeGroundMarksSamplesResult, CsharpEngineServicesError> {
        let points =
            unsafe { borrowed_slice(request.points, request.points_len, "ground points")? };
        let spatial = self.spatial.clone();
        let marks = self.live(request.marks)?;
        let placement = marks.placement(&spatial);
        let samples: Vec<NativeGroundMark> = points
            .iter()
            .map(|point| {
                let point = vector(*point);
                let [x, y, z] = std::array::from_fn(|axis| point[axis] - placement[axis]);
                native_mark(marks.store.read(x, y, z))
            })
            .collect();
        Ok(self.lend(samples))
    }

    /// Marks for the product to read until its next call.
    fn lend(&mut self, marks: Vec<NativeGroundMark>) -> NativeGroundMarksSamplesResult {
        let result = NativeGroundMarksSamplesResult {
            marks: marks.as_ptr(),
            marks_len: marks.len(),
        };
        self.borrowed.hold(marks);
        result
    }

    fn sample_area(
        &mut self,
        request: &NativeGroundMarksAreaRequest,
    ) -> Result<NativeGroundMarksSamplesResult, CsharpEngineServicesError> {
        let (width, length) = (request.width, request.length);
        if u64::from(width) * u64::from(length) > MOST_AREA {
            return Err(refused(format!(
                "an area of ground marks is {MOST_AREA} cells at most, not {width} by {length}"
            )));
        }
        let spatial = self.spatial.clone();
        let marks = self.live(request.marks)?;
        let placement = marks.placement(&spatial);
        let corner = vector(request.corner);
        let [x, y, z] = std::array::from_fn(|axis| corner[axis] - placement[axis]);
        let first = [x, z].map(|v: f64| (v / marks.store.grid().cell_size).floor() as i64);
        let cells = (marks.store).read_area(y, first, width as usize, length as usize);
        let cells = cells.into_iter().map(native_mark).collect();
        Ok(self.lend(cells))
    }

    fn capture(
        &mut self,
        handle: NativeGroundMarksHandle,
    ) -> Result<NativeByteResult, CsharpEngineServicesError> {
        let bytes = self.live(handle)?.store.capture();
        let result = NativeByteResult {
            bytes: bytes.as_ptr(),
            len: bytes.len(),
        };
        self.borrowed.hold(bytes);
        Ok(result)
    }

    fn restore(
        &mut self,
        request: &NativeGroundMarksRestoreRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let captured = unsafe {
            borrowed_slice(
                request.captured.bytes,
                request.captured.len,
                "captured ground marks",
            )?
        };
        if !self.live(request.marks)?.store.restore(captured) {
            return Err(refused(
                "the bytes hold no marks of this cell size and storey height",
            ));
        }
        Ok(())
    }

    fn hide(&mut self, handle: NativeGroundMarksHandle) {
        self.shown.marks.take_if(|shown| *shown == handle.value);
    }
}

fn native_mark(mark: Mark) -> NativeGroundMark {
    NativeGroundMark {
        pressed: mark.pressed,
        rim: mark.rim,
        ground: u32::from(mark.ground),
    }
}

fn vector(v: NativeVec3) -> [f64; 3] {
    [v.x, v.y, v.z].map(f64::from)
}

pub(crate) fn api(
    bridge: &mut RuntimeGroundMarksBridge,
    appearance: &RuntimeAppearanceBridge,
) -> NativeGroundMarksApi {
    bridge.bind_appearance(appearance);
    NativeGroundMarksApi {
        context: (bridge as *mut RuntimeGroundMarksBridge).cast(),
        create,
        destroy,
        set_grounds,
        set_surfaces,
        set_stamp,
        press,
        fill,
        clear,
        sample,
        sample_area,
        capture,
        restore,
        show,
        hide,
        read,
    }
}

unsafe extern "C" fn create(
    context: *mut c_void,
    request: *const NativeGroundMarksCreateRequest,
    result: *mut NativeGroundMarksHandle,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        error,
        |bridge: &mut RuntimeGroundMarksBridge| bridge.create(&*request),
    )
}

unsafe extern "C" fn destroy(
    context: *mut c_void,
    marks: NativeGroundMarksHandle,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        error,
        |bridge: &mut RuntimeGroundMarksBridge| {
            bridge.destroy(marks);
            Ok::<_, CsharpEngineServicesError>(())
        },
    )
}

unsafe extern "C" fn set_grounds(
    context: *mut c_void,
    request: *const NativeSoftGroundsRequest,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        error,
        |bridge: &mut RuntimeGroundMarksBridge| bridge.set_grounds(&*request),
    )
}

unsafe extern "C" fn set_surfaces(
    context: *mut c_void,
    request: *const NativeSoftSurfacesRequest,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        error,
        |bridge: &mut RuntimeGroundMarksBridge| bridge.set_surfaces(&*request),
    )
}

unsafe extern "C" fn set_stamp(
    context: *mut c_void,
    request: *const NativeGroundStampRequest,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        error,
        |bridge: &mut RuntimeGroundMarksBridge| bridge.set_stamp(&*request),
    )
}

unsafe extern "C" fn press(
    context: *mut c_void,
    request: *const NativeGroundPressesRequest,
    result: *mut NativeGroundPressedResult,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        error,
        |bridge: &mut RuntimeGroundMarksBridge| bridge.press(&*request),
    )
}

unsafe extern "C" fn fill(
    context: *mut c_void,
    request: *const NativeGroundFillRequest,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        error,
        |bridge: &mut RuntimeGroundMarksBridge| bridge.fill(&*request),
    )
}

unsafe extern "C" fn clear(
    context: *mut c_void,
    marks: NativeGroundMarksHandle,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        error,
        |bridge: &mut RuntimeGroundMarksBridge| {
            bridge.live(marks)?.store.clear();
            Ok::<_, CsharpEngineServicesError>(())
        },
    )
}

unsafe extern "C" fn sample(
    context: *mut c_void,
    request: *const NativeGroundMarksSampleRequest,
    result: *mut NativeGroundMarksSamplesResult,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        error,
        |bridge: &mut RuntimeGroundMarksBridge| bridge.sample(&*request),
    )
}

unsafe extern "C" fn sample_area(
    context: *mut c_void,
    request: *const NativeGroundMarksAreaRequest,
    result: *mut NativeGroundMarksSamplesResult,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        error,
        |bridge: &mut RuntimeGroundMarksBridge| bridge.sample_area(&*request),
    )
}

unsafe extern "C" fn capture(
    context: *mut c_void,
    marks: NativeGroundMarksHandle,
    result: *mut NativeByteResult,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        error,
        |bridge: &mut RuntimeGroundMarksBridge| bridge.capture(marks),
    )
}

unsafe extern "C" fn restore(
    context: *mut c_void,
    request: *const NativeGroundMarksRestoreRequest,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        error,
        |bridge: &mut RuntimeGroundMarksBridge| bridge.restore(&*request),
    )
}

unsafe extern "C" fn show(
    context: *mut c_void,
    marks: NativeGroundMarksHandle,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        error,
        |bridge: &mut RuntimeGroundMarksBridge| {
            bridge.live(marks)?;
            bridge.shown.marks = Some(marks.value);
            Ok::<_, CsharpEngineServicesError>(())
        },
    )
}

unsafe extern "C" fn hide(
    context: *mut c_void,
    marks: NativeGroundMarksHandle,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        error,
        |bridge: &mut RuntimeGroundMarksBridge| {
            bridge.hide(marks);
            Ok::<_, CsharpEngineServicesError>(())
        },
    )
}

unsafe extern "C" fn read(
    context: *mut c_void,
    marks: NativeGroundMarksHandle,
    readout: *mut NativeGroundMarksReadout,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        readout,
        error,
        |bridge: &mut RuntimeGroundMarksBridge| {
            let store = &bridge.live(marks)?.store;
            Ok::<_, CsharpEngineServicesError>(NativeGroundMarksReadout {
                tiles: store.tiles() as u32,
                bytes: store.bytes() as u64,
            })
        },
    )
}

#[cfg(test)]
#[path = "ground_marks_tests.rs"]
mod tests;
