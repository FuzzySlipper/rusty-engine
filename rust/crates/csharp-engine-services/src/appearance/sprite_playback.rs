use super::*;

const MAX_SPRITE_PLAYBACK_TRANSITIONS_PER_ADVANCE: usize = 16_384;
/// The duration a playback frame given none that is positive is shown for:
/// a zero or negative one would cross every frame of a looping sequence
/// until the transition bound refused each update.
const MIN_SPRITE_PLAYBACK_FRAME_SECONDS: f64 = 1.0 / 1_000.0;

#[derive(Clone)]
pub(super) struct RuntimeSpritePlayback {
    appearance: u64,
    atlas: u64,
    frames: Vec<NativeSpritePlaybackFrame>,
    markers: Vec<NativeSpritePlaybackMarker>,
    loop_mode: NativeSpritePlaybackLoopMode,
    playback_rate: f64,
    state: NativeSpritePlaybackState,
    frame_index: usize,
    elapsed_in_frame_seconds: f64,
    cycle: u64,
    revision: u64,
    next_crossing_sequence: u64,
    last_update: Option<SpritePlaybackUpdateIdentity>,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct SpritePlaybackUpdateIdentity {
    generation: u64,
    control_revision: u64,
    simulation_step: u64,
    admitted_step_count: u32,
}

impl RuntimeAppearanceBridge {
    pub(super) unsafe fn create_sprite_playback(
        &mut self,
        request: &NativeSpritePlaybackCreateRequest,
    ) -> Result<NativeSpritePlaybackHandle, CsharpEngineServicesError> {
        let frames = borrowed_slice(request.frames, request.frames_len, "sprite playback frames")?;
        let markers = borrowed_slice(
            request.markers,
            request.markers_len,
            "sprite playback markers",
        )?;
        // The sequence's first entry is shown and indexed from.
        if frames.is_empty() {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_SPRITE_PLAYBACK_FRAMES",
                "sprite playback must contain at least one sequence entry",
            ));
        }
        // A rate or duration that is not finite is refused: an infinite
        // rate would cross frames without end. A rate of 0 or less holds the
        // frame.
        if !request.playback_rate.is_finite() {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_SPRITE_PLAYBACK_RATE",
                "sprite playback rate must be finite",
            ));
        }
        if !frames
            .iter()
            .all(|frame| frame.duration_seconds.is_finite())
        {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_SPRITE_PLAYBACK_DURATION",
                "sprite playback frame duration must be finite",
            ));
        }
        let playback_rate = request.playback_rate;
        let mut perceived = Perceived::new();
        if playback_rate <= 0.0 {
            perceived.push((
                "CSHARP_SPRITE_PLAYBACK_RATE",
                format!("sprite playback rate {playback_rate} is not positive: it holds its frame"),
            ));
        }
        let state = &self.call.state;
        let atlas = state
            .sprite_atlases
            .get(&request.atlas.value)
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_SPRITE_ATLAS_HANDLE",
                    "sprite atlas is not live",
                )
            })?;
        let appearance_atlas = state
            .sprite_appearance_atlases
            .get(&request.appearance.value)
            .copied()
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_SPRITE_ATLAS_APPEARANCE",
                    "appearance is not an atlas-backed sprite",
                )
            })?;
        if appearance_atlas != request.atlas.value {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_SPRITE_PLAYBACK_ATLAS",
                "sprite playback atlas does not own the supplied appearance",
            ));
        }
        if let Some(frame) = frames.iter().find(|frame| frame.duration_seconds <= 0.0) {
            perceived.push((
                "CSHARP_SPRITE_PLAYBACK_DURATION",
                format!(
                    "sprite playback frame duration {} is not positive: it is shown for {MIN_SPRITE_PLAYBACK_FRAME_SECONDS} s",
                    frame.duration_seconds
                ),
            ));
        }
        // A frame shown for no time or less is shown for the shortest, so an
        // advance makes progress.
        let frames: Vec<NativeSpritePlaybackFrame> = frames
            .iter()
            .map(|frame| NativeSpritePlaybackFrame {
                duration_seconds: if frame.duration_seconds > 0.0 {
                    frame.duration_seconds
                } else {
                    MIN_SPRITE_PLAYBACK_FRAME_SECONDS
                },
                ..*frame
            })
            .collect();
        if let Some(frame) = frames
            .iter()
            .find(|frame| !atlas.frames.contains_key(&frame.frame_id))
        {
            perceived.push((
                "CSHARP_SPRITE_PLAYBACK_FRAME",
                format!(
                    "sprite playback frame {} is absent from the atlas: the whole texture is drawn",
                    frame.frame_id
                ),
            ));
        }
        // A marker past the sequence never fires.
        if let Some(marker) = markers
            .iter()
            .find(|marker| marker.frame_index as usize >= frames.len())
        {
            perceived.push((
                "CSHARP_SPRITE_PLAYBACK_MARKER",
                format!(
                    "sprite playback marker {} names frame index {}, outside the sequence: it never fires",
                    marker.marker_id, marker.frame_index
                ),
            ));
        }
        let handle = state.next_sprite_playback;
        let first_frame = frames[0].frame_id;
        self.set_sprite_frame(NativeSpriteFrameUpdateRequest {
            appearance: request.appearance,
            frame_id: first_frame,
        })?;
        let call = &mut self.call;
        let state = &mut call.state;
        state.next_sprite_playback = handle + 1;
        state.sprite_playbacks.insert(
            handle,
            RuntimeSpritePlayback {
                appearance: request.appearance.value,
                atlas: request.atlas.value,
                frames,
                markers: markers.to_vec(),
                loop_mode: request.loop_mode,
                playback_rate,
                state: NativeSpritePlaybackState::Stopped,
                frame_index: 0,
                elapsed_in_frame_seconds: 0.0,
                cycle: 0,
                revision: 0,
                next_crossing_sequence: 1,
                last_update: None,
            },
        );
        state
            .sprite_playbacks_by_atlas
            .entry(request.atlas.value)
            .or_default()
            .insert(handle);
        state
            .sprite_playbacks_by_appearance
            .entry(request.appearance.value)
            .or_default()
            .insert(handle);
        self.warn_perceived(perceived);
        Ok(NativeSpritePlaybackHandle { value: handle })
    }

    pub(super) fn destroy_sprite_playback(
        &mut self,
        playback: NativeSpritePlaybackHandle,
    ) -> Result<(), CsharpEngineServicesError> {
        let call = &mut self.call;
        let Some(value) = call.state.sprite_playbacks.remove(&playback.value) else {
            return Ok(());
        };
        if let Some(values) = call.state.sprite_playbacks_by_atlas.get_mut(&value.atlas) {
            values.remove(&playback.value);
        }
        if let Some(values) = call
            .state
            .sprite_playbacks_by_appearance
            .get_mut(&value.appearance)
        {
            values.remove(&playback.value);
        }
        Ok(())
    }

    pub(super) fn control_sprite_playback(
        &mut self,
        request: NativeSpritePlaybackControlRequest,
    ) -> Result<NativeSpritePlaybackReadout, CsharpEngineServicesError> {
        let mut playback = self.sprite_playback(request.playback)?;
        match request.control {
            NativeSpritePlaybackControl::Start
                if playback.state == NativeSpritePlaybackState::Stopped =>
            {
                playback.state = NativeSpritePlaybackState::Playing;
            }
            NativeSpritePlaybackControl::Pause
                if playback.state == NativeSpritePlaybackState::Playing =>
            {
                playback.state = NativeSpritePlaybackState::Paused;
            }
            NativeSpritePlaybackControl::Resume
                if playback.state == NativeSpritePlaybackState::Paused =>
            {
                playback.state = NativeSpritePlaybackState::Playing;
            }
            NativeSpritePlaybackControl::Stop
                if matches!(
                    playback.state,
                    NativeSpritePlaybackState::Playing
                        | NativeSpritePlaybackState::Paused
                        | NativeSpritePlaybackState::Completed
                ) =>
            {
                reset_sprite_playback(&mut playback, NativeSpritePlaybackState::Stopped);
            }
            NativeSpritePlaybackControl::Restart => {
                reset_sprite_playback(&mut playback, NativeSpritePlaybackState::Playing);
            }
            _ => {
                return Err(CsharpEngineServicesError::new(
                    "CSHARP_SPRITE_PLAYBACK_TRANSITION",
                    "sprite playback control is invalid for the current state",
                ));
            }
        }
        playback.revision += 1;
        let frame_id = playback.frames[playback.frame_index].frame_id;
        self.set_sprite_frame(NativeSpriteFrameUpdateRequest {
            appearance: NativeAppearanceHandle {
                value: playback.appearance,
            },
            frame_id,
        })?;
        let readout = sprite_playback_readout(&playback);
        self.call
            .state
            .sprite_playbacks
            .insert(request.playback.value, playback);
        Ok(readout)
    }

    pub(super) fn select_sprite_playback_frame(
        &mut self,
        request: NativeSpritePlaybackFrameSelectionRequest,
    ) -> Result<NativeSpritePlaybackReadout, CsharpEngineServicesError> {
        let mut playback = self.sprite_playback(request.playback)?;
        let frame_index = usize::try_from(request.frame_index).map_err(|_| {
            CsharpEngineServicesError::new(
                "CSHARP_SPRITE_PLAYBACK_FRAME_INDEX",
                "sprite playback frame index is outside the admitted sequence",
            )
        })?;
        let frame_id = playback
            .frames
            .get(frame_index)
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_SPRITE_PLAYBACK_FRAME_INDEX",
                    "sprite playback frame index is outside the admitted sequence",
                )
            })?
            .frame_id;
        let revision = playback.revision + 1;

        // Validate and update the renderer-owned sprite before committing the
        // copied playback cursor. Because both mutations live in the staged
        // appearance call, callback failure still rolls the pair back.
        self.set_sprite_frame(NativeSpriteFrameUpdateRequest {
            appearance: NativeAppearanceHandle {
                value: playback.appearance,
            },
            frame_id,
        })?;
        playback.frame_index = frame_index;
        playback.elapsed_in_frame_seconds = 0.0;
        playback.revision = revision;
        playback.state = sprite_playback_state_after_selection(playback.state);
        let readout = sprite_playback_readout(&playback);
        self.call
            .state
            .sprite_playbacks
            .insert(request.playback.value, playback);
        Ok(readout)
    }

    pub(super) fn advance_sprite_playback(
        &mut self,
        request: NativeSpritePlaybackAdvanceRequest,
    ) -> Result<NativeSpritePlaybackAdvanceResult, CsharpEngineServicesError> {
        let facts = self.call.admitted_update.ok_or_else(|| {
            CsharpEngineServicesError::new(
                "CSHARP_SPRITE_PLAYBACK_UPDATE",
                "sprite playback can advance only during the active Product.Update callback",
            )
        })?;
        let mut playback = self.sprite_playback(request.playback)?;
        // Its appearance or atlas released, a playback stops advancing,
        // quietly: the release warned.
        let state = &self.call.state;
        let drawn = state.appearances.contains_key(&playback.appearance)
            && state
                .sprite_appearance_atlases
                .get(&playback.appearance)
                .is_some_and(|atlas| state.sprite_atlases.contains_key(atlas));
        if !drawn {
            return Ok(NativeSpritePlaybackAdvanceResult {
                crossings: std::ptr::null(),
                crossings_len: 0,
                readout: sprite_playback_readout(&playback),
                advanced: false,
            });
        }
        // The facts are the Engine's own: their identity only grows, and
        // their realtime step is positive.
        let identity = SpritePlaybackUpdateIdentity {
            generation: facts.generation,
            control_revision: facts.control_revision,
            simulation_step: facts.simulation_step,
            admitted_step_count: facts.admitted_step_count,
        };
        let duplicate = playback.last_update == Some(identity);
        let mut crossings = Vec::new();
        let mut advanced = false;
        if !duplicate {
            playback.last_update = Some(identity);
            if playback.state == NativeSpritePlaybackState::Playing && facts.admitted_step_count > 0
            {
                let mut remaining = facts.fixed_delta_seconds
                    * f64::from(facts.admitted_step_count)
                    * playback.playback_rate;
                advanced = remaining > 0.0;
                let mut transitions = 0usize;
                while remaining > 0.0 && playback.state == NativeSpritePlaybackState::Playing {
                    let duration = playback.frames[playback.frame_index].duration_seconds;
                    let until_boundary = duration - playback.elapsed_in_frame_seconds;
                    if remaining < until_boundary {
                        playback.elapsed_in_frame_seconds += remaining;
                        remaining = 0.0;
                        continue;
                    }
                    remaining -= until_boundary;
                    transitions += 1;
                    if transitions > MAX_SPRITE_PLAYBACK_TRANSITIONS_PER_ADVANCE {
                        return Err(CsharpEngineServicesError::new(
                            "CSHARP_SPRITE_PLAYBACK_ADVANCE",
                            "one admitted update crossed too many sprite playback frames",
                        ));
                    }
                    if playback.frame_index + 1 == playback.frames.len() {
                        match playback.loop_mode {
                            NativeSpritePlaybackLoopMode::OneShot => {
                                playback.elapsed_in_frame_seconds = duration;
                                playback.state = NativeSpritePlaybackState::Completed;
                                remaining = 0.0;
                                continue;
                            }
                            NativeSpritePlaybackLoopMode::Loop => {
                                playback.frame_index = 0;
                                playback.cycle += 1;
                            }
                        }
                    } else {
                        playback.frame_index += 1;
                    }
                    playback.elapsed_in_frame_seconds = 0.0;
                    append_sprite_playback_markers(&mut playback, &mut crossings)?;
                }
                if advanced {
                    playback.revision += 1;
                }
            }
        }
        let frame_id = playback.frames[playback.frame_index].frame_id;
        if advanced {
            self.set_sprite_frame(NativeSpriteFrameUpdateRequest {
                appearance: NativeAppearanceHandle {
                    value: playback.appearance,
                },
                frame_id,
            })?;
        }
        let readout = sprite_playback_readout(&playback);
        let boxed = crossings.into_boxed_slice();
        let crossings_pointer = if boxed.is_empty() {
            std::ptr::null()
        } else {
            boxed.as_ptr()
        };
        let result = NativeSpritePlaybackAdvanceResult {
            crossings: crossings_pointer,
            crossings_len: boxed.len(),
            readout,
            advanced,
        };
        self.call
            .state
            .sprite_playbacks
            .insert(request.playback.value, playback);
        self.borrowed.hold(boxed);
        Ok(result)
    }

    /// The frame a playback shows `elapsed_seconds` after it starts. A time
    /// that is not finite is refused; a negative one samples the start.
    pub(super) fn sample_sprite_playback(
        &mut self,
        request: NativeSpritePlaybackSampleRequest,
    ) -> Result<NativeSpritePlaybackSample, CsharpEngineServicesError> {
        let elapsed = request.elapsed_seconds;
        if !elapsed.is_finite() {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_SPRITE_PLAYBACK_SAMPLE",
                "sprite playback sample time must be finite",
            ));
        }
        let playback = self.sprite_playback(request.playback)?;
        // A held or reversed rate samples the start.
        let sample = sample_sprite_playback_at(
            &playback,
            (elapsed.max(0.0) * playback.playback_rate).max(0.0),
        );
        if elapsed < 0.0 {
            self.request_warnings
                .warn("CSHARP_SPRITE_PLAYBACK_SAMPLE", || {
                    format!(
                        "sprite playback sample time {elapsed} is negative: it samples the start"
                    )
                });
        }
        Ok(sample)
    }

    pub(super) fn read_sprite_playback(
        &self,
        playback: NativeSpritePlaybackHandle,
    ) -> Result<NativeSpritePlaybackReadout, CsharpEngineServicesError> {
        Ok(sprite_playback_readout(&self.sprite_playback(playback)?))
    }

    fn sprite_playback(
        &self,
        playback: NativeSpritePlaybackHandle,
    ) -> Result<RuntimeSpritePlayback, CsharpEngineServicesError> {
        self.call
            .state
            .sprite_playbacks
            .get(&playback.value)
            .cloned()
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_SPRITE_PLAYBACK_HANDLE",
                    "sprite playback is not live",
                )
            })
    }
}

fn reset_sprite_playback(playback: &mut RuntimeSpritePlayback, state: NativeSpritePlaybackState) {
    playback.state = state;
    playback.frame_index = 0;
    playback.elapsed_in_frame_seconds = 0.0;
    playback.cycle = 0;
}

pub(super) fn sprite_playback_state_after_selection(
    state: NativeSpritePlaybackState,
) -> NativeSpritePlaybackState {
    match state {
        NativeSpritePlaybackState::Completed => NativeSpritePlaybackState::Paused,
        state => state,
    }
}

fn sprite_playback_readout(playback: &RuntimeSpritePlayback) -> NativeSpritePlaybackReadout {
    NativeSpritePlaybackReadout {
        frame_id: playback.frames[playback.frame_index].frame_id,
        frame_index: playback.frame_index as u32,
        state: playback.state,
        elapsed_in_frame_seconds: playback.elapsed_in_frame_seconds,
        cycle: playback.cycle,
        revision: playback.revision,
        completed: playback.state == NativeSpritePlaybackState::Completed,
    }
}

fn append_sprite_playback_markers(
    playback: &mut RuntimeSpritePlayback,
    crossings: &mut Vec<NativeSpritePlaybackMarkerCrossing>,
) -> Result<(), CsharpEngineServicesError> {
    for marker in playback
        .markers
        .iter()
        .filter(|marker| marker.frame_index as usize == playback.frame_index)
    {
        let sequence = playback.next_crossing_sequence;
        playback.next_crossing_sequence = sequence + 1;
        crossings.push(NativeSpritePlaybackMarkerCrossing {
            marker_id: marker.marker_id,
            frame_id: playback.frames[playback.frame_index].frame_id,
            frame_index: playback.frame_index as u32,
            cycle: playback.cycle,
            crossing_sequence: sequence,
        });
    }
    Ok(())
}

/// The frame at `elapsed_seconds`, not negative; past every frame (an
/// infinite time), the last.
fn sample_sprite_playback_at(
    playback: &RuntimeSpritePlayback,
    elapsed_seconds: f64,
) -> NativeSpritePlaybackSample {
    let total = playback
        .frames
        .iter()
        .map(|frame| frame.duration_seconds)
        .sum::<f64>();
    let (mut remaining, cycle, completed) = match playback.loop_mode {
        NativeSpritePlaybackLoopMode::OneShot if elapsed_seconds >= total => {
            (elapsed_seconds, 0, true)
        }
        NativeSpritePlaybackLoopMode::OneShot => (elapsed_seconds, 0, false),
        // Past `u64::MAX` cycles the count saturates.
        NativeSpritePlaybackLoopMode::Loop => (
            elapsed_seconds % total,
            (elapsed_seconds / total).floor() as u64,
            false,
        ),
    };
    if !completed {
        for (frame_index, frame) in playback.frames.iter().enumerate() {
            if remaining < frame.duration_seconds {
                return NativeSpritePlaybackSample {
                    frame_id: frame.frame_id,
                    frame_index: frame_index as u32,
                    elapsed_in_frame_seconds: remaining,
                    cycle,
                    completed,
                };
            }
            remaining -= frame.duration_seconds;
        }
    }
    let frame_index = playback.frames.len() - 1;
    NativeSpritePlaybackSample {
        frame_id: playback.frames[frame_index].frame_id,
        frame_index: frame_index as u32,
        elapsed_in_frame_seconds: playback.frames[frame_index].duration_seconds,
        cycle,
        completed,
    }
}

pub(crate) unsafe extern "C" fn create_sprite_playback(
    context: *mut c_void,
    request: *const NativeSpritePlaybackCreateRequest,
    result: *mut NativeSpritePlaybackHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| bridge.create_sprite_playback(&*request),
    )
}

pub(crate) unsafe extern "C" fn destroy_sprite_playback(
    context: *mut c_void,
    playback: NativeSpritePlaybackHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| bridge.destroy_sprite_playback(playback),
    )
}

pub(crate) unsafe extern "C" fn control_sprite_playback(
    context: *mut c_void,
    request: NativeSpritePlaybackControlRequest,
    result: *mut NativeSpritePlaybackReadout,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| bridge.control_sprite_playback(request),
    )
}

pub(crate) unsafe extern "C" fn select_sprite_playback_frame(
    context: *mut c_void,
    request: NativeSpritePlaybackFrameSelectionRequest,
    result: *mut NativeSpritePlaybackReadout,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| bridge.select_sprite_playback_frame(request),
    )
}

pub(crate) unsafe extern "C" fn advance_sprite_playback(
    context: *mut c_void,
    request: *const NativeSpritePlaybackAdvanceRequest,
    result: *mut NativeSpritePlaybackAdvanceResult,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| bridge.advance_sprite_playback(*request),
    )
}

pub(crate) unsafe extern "C" fn sample_sprite_playback(
    context: *mut c_void,
    request: NativeSpritePlaybackSampleRequest,
    result: *mut NativeSpritePlaybackSample,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| bridge.sample_sprite_playback(request),
    )
}

pub(crate) unsafe extern "C" fn read_sprite_playback(
    context: *mut c_void,
    playback: NativeSpritePlaybackHandle,
    result: *mut NativeSpritePlaybackReadout,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| bridge.read_sprite_playback(playback),
    )
}
