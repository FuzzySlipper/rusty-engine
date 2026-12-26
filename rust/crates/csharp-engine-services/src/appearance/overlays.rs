use super::*;

/// One overlay set's landmark pairs as the renderer measured them, for
/// [`RuntimeAppearanceBridge::ingest_landmarks`].
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct LandmarkSetReport {
    pub name: String,
    pub revision: u64,
    pub pairs: Vec<LandmarkPairReport>,
}

/// One pair's judging and, when both landmarks were drawn, its measures in
/// the world (see `NativeLandmarkMeasure`).
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct LandmarkPairReport {
    pub name: String,
    pub tolerance: f32,
    pub aim: LandmarkAim,
    pub angle_tolerance: f32,
    pub drawn: Option<LandmarkPairDrawn>,
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct LandmarkPairDrawn {
    pub distance: f32,
    pub angle: Option<f32>,
    pub within: bool,
    pub from: [f32; 3],
    pub to: [f32; 3],
    pub offset: [f32; 3],
}

impl RuntimeAppearanceBridge {
    /// Replaces the landmark measures with the renderer's latest, measured
    /// on a scene showing simulation `step`.
    pub(crate) fn ingest_landmarks(&mut self, step: u64, sets: Vec<LandmarkSetReport>) {
        self.landmarks = (
            step,
            sets.into_iter()
                .map(|set| (set.name.clone(), set))
                .collect(),
        );
    }

    fn read_landmarks(
        &mut self,
        request: &NativeLandmarkReadRequest,
    ) -> Result<NativeLandmarkReadResult, CsharpEngineServicesError> {
        let name =
            unsafe { borrowed_utf8(request.set.bytes, request.set.len, "landmark set name") }?;
        let (step, sets) = &self.landmarks;
        let Some(set) = sets.get(name) else {
            return Ok(NativeLandmarkReadResult {
                pairs: std::ptr::null(),
                pairs_len: 0,
                step: 0,
                revision: 0,
                measured: false,
            });
        };
        let vec = |[x, y, z]: [f32; 3]| NativeVec3 { x, y, z };
        let names: Box<[Box<str>]> = set
            .pairs
            .iter()
            .map(|pair| pair.name.as_str().into())
            .collect();
        let pairs: Box<[NativeLandmarkMeasure]> = set
            .pairs
            .iter()
            .zip(&names)
            .map(|(pair, name)| {
                let drawn = pair.drawn;
                NativeLandmarkMeasure {
                    name: NativeUtf8Slice {
                        bytes: name.as_ptr(),
                        len: name.len(),
                    },
                    tolerance: pair.tolerance,
                    aim: match pair.aim {
                        LandmarkAim::None => NativeLandmarkAim::None,
                        LandmarkAim::Axis => NativeLandmarkAim::Axis,
                        LandmarkAim::Point => NativeLandmarkAim::Point,
                        LandmarkAim::Line => NativeLandmarkAim::Line,
                    },
                    angle_tolerance: pair.angle_tolerance,
                    drawn: drawn.is_some(),
                    within: drawn.is_some_and(|drawn| drawn.within),
                    distance: drawn.map_or(0.0, |drawn| drawn.distance),
                    has_angle: drawn.is_some_and(|drawn| drawn.angle.is_some()),
                    angle: drawn.and_then(|drawn| drawn.angle).unwrap_or(0.0),
                    from: vec(drawn.map_or([0.0; 3], |drawn| drawn.from)),
                    to: vec(drawn.map_or([0.0; 3], |drawn| drawn.to)),
                    offset: vec(drawn.map_or([0.0; 3], |drawn| drawn.offset)),
                }
            })
            .collect();
        let result = NativeLandmarkReadResult {
            pairs: pairs.as_ptr(),
            pairs_len: pairs.len(),
            step: *step,
            revision: set.revision,
            measured: true,
        };
        self.borrowed.hold((names, pairs));
        Ok(result)
    }
}

pub(crate) unsafe extern "C" fn read_landmarks(
    context: *mut c_void,
    request: *const NativeLandmarkReadRequest,
    result: *mut NativeLandmarkReadResult,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| {
            let request = &*request;
            bridge.read_landmarks(request)
        },
    )
}

fn overlay_space(space: NativeOverlaySpace, entity: u64, joint: u32) -> OverlaySpace {
    match space {
        NativeOverlaySpace::World => OverlaySpace::World,
        NativeOverlaySpace::Model => OverlaySpace::Model { entity },
        NativeOverlaySpace::Joint => OverlaySpace::Joint { entity, joint },
        NativeOverlaySpace::Camera => OverlaySpace::Camera,
    }
}

pub(super) fn landmark(row: &NativeLandmark) -> Landmark {
    let vec = |value: NativeVec3| [value.x, value.y, value.z];
    let entity = row.entity;
    match row.kind {
        NativeLandmarkKind::At => Landmark::At {
            space: overlay_space(row.space, entity, row.joint),
            point: vec(row.point),
            rotation: [
                row.rotation.x,
                row.rotation.y,
                row.rotation.z,
                row.rotation.w,
            ],
            axis: vec(row.axis),
        },
        NativeLandmarkKind::Between => Landmark::Between {
            entity,
            from: row.joint,
            to: row.joint_b,
            amount: row.amount,
        },
        NativeLandmarkKind::Beyond => Landmark::Beyond {
            entity,
            previous: row.joint,
            last: row.joint_b,
            amount: row.amount,
        },
        NativeLandmarkKind::Palm => Landmark::Palm {
            entity,
            wrist: row.joint,
            index: row.joint_b,
            middle: row.joint_c,
            pinky: row.joint_d,
            along: row.amount,
            depth: row.depth,
            left: row.left,
        },
    }
}

pub(crate) unsafe extern "C" fn show_overlay_set(
    context: *mut c_void,
    request: *const NativeOverlaySetShowRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| {
            let request = &*request;
            let name =
                unsafe { borrowed_utf8(request.name.bytes, request.name.len, "overlay set name") }?;
            let call = &mut bridge.call;
            call.state.overlay_sayings += 1;
            let said = call.state.overlay_sayings;
            push_extra_frame(
                call,
                render_model::RenderFrameDiff::from_ops(vec![RenderDiff::ShowOverlaySet {
                    name: name.to_owned(),
                    shown: request.shown,
                    said,
                }]),
            );
            Ok::<(), CsharpEngineServicesError>(())
        },
    )
}

pub(crate) unsafe extern "C" fn publish_overlay_set(
    context: *mut c_void,
    request: *const NativeOverlaySetRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| {
            let request = &*request;
            let name =
                unsafe { borrowed_utf8(request.name.bytes, request.name.len, "overlay set name") }?;
            let rows =
                unsafe { borrowed_slice(request.items, request.items_len, "overlay items") }?;
            let items = rows
                .iter()
                .map(|row| {
                    let vec = |value: NativeVec3| [value.x, value.y, value.z];
                    let rotation = [
                        row.rotation.x,
                        row.rotation.y,
                        row.rotation.z,
                        row.rotation.w,
                    ];
                    let shape = match row.shape {
                        NativeOverlayShape::Segment => OverlayShape::Segment {
                            from: vec(row.a),
                            to: vec(row.b),
                        },
                        NativeOverlayShape::Marker => OverlayShape::Marker {
                            at: vec(row.a),
                            size: row.size,
                        },
                        NativeOverlayShape::Axes => OverlayShape::Axes {
                            at: vec(row.a),
                            rotation,
                            length: row.size,
                        },
                        NativeOverlayShape::WireBox => OverlayShape::WireBox {
                            center: vec(row.a),
                            half_extents: vec(row.b),
                            rotation,
                        },
                        NativeOverlayShape::WireSphere => OverlayShape::WireSphere {
                            center: vec(row.a),
                            radius: row.size,
                        },
                        NativeOverlayShape::Frustum => OverlayShape::Frustum {
                            at: vec(row.a),
                            rotation,
                            fov_y_degrees: row.lens.x,
                            aspect: row.lens.y,
                            near: row.lens.z,
                            far: row.lens.w,
                        },
                        NativeOverlayShape::Label => OverlayShape::Label {
                            at: vec(row.a),
                            text: unsafe {
                                borrowed_utf8(row.text.bytes, row.text.len, "overlay label")
                            }?
                            .to_owned(),
                        },
                    };
                    Ok(OverlayItem {
                        shape,
                        space: overlay_space(row.space, row.entity, row.joint),
                        color: [row.color.r, row.color.g, row.color.b, row.color.a],
                        on_top: row.on_top,
                    })
                })
                .collect::<Result<Vec<_>, CsharpEngineServicesError>>()?;
            let rows =
                unsafe { borrowed_slice(request.pairs, request.pairs_len, "landmark pairs") }?;
            let pairs = rows
                .iter()
                .map(|row| {
                    Ok(LandmarkPair {
                        name: unsafe {
                            borrowed_utf8(row.name.bytes, row.name.len, "landmark pair name")
                        }?
                        .to_owned(),
                        from: landmark(&row.from),
                        to: landmark(&row.to),
                        tolerance: row.tolerance,
                        aim: match row.aim {
                            NativeLandmarkAim::None => LandmarkAim::None,
                            NativeLandmarkAim::Axis => LandmarkAim::Axis,
                            NativeLandmarkAim::Point => LandmarkAim::Point,
                            NativeLandmarkAim::Line => LandmarkAim::Line,
                        },
                        angle_tolerance: row.angle_tolerance,
                    })
                })
                .collect::<Result<Vec<_>, CsharpEngineServicesError>>()?;
            let call = &mut bridge.call;
            push_extra_frame(
                call,
                render_model::RenderFrameDiff::from_ops(vec![RenderDiff::SetOverlaySet {
                    name: name.to_owned(),
                    set: OverlaySetDescriptor { items, pairs },
                }]),
            );
            Ok::<(), CsharpEngineServicesError>(())
        },
    )
}
