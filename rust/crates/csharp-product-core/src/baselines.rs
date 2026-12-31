use super::*;
use csharp_engine_services::{CsharpAppearanceCallOutput, CsharpEngineCallOutput};

impl<O: RuntimeOutputs> CsharpProductRuntime<O> {
    fn snapshot_outputs(&self) -> Result<Vec<RuntimePublication>, CsharpProductRuntimeError> {
        let mut outputs =
            service_outputs(self.services.snapshot_outputs(ui_binding(&self.lifecycle)))?;
        self.outputs.take_played_audio(&mut outputs);
        Ok(outputs)
    }

    /// The committed world as a fresh renderer would be built from it.
    pub fn committed_scene(&self) -> Result<SceneCall, CsharpProductRuntimeError> {
        let mut baseline =
            service_outputs(self.services.snapshot_outputs(ui_binding(&self.lifecycle)))?;
        Ok(outputs::take_scene_call(
            &self.services,
            &mut baseline,
            self.frame_simulation(),
        ))
    }

    pub(crate) fn tag_complete_baseline(
        &self,
        outputs: Vec<RuntimePublication>,
    ) -> Result<Vec<RuntimePublication>, ProductHostRuntimeError> {
        self.rebind_outputs(outputs)
            .map_err(|error| self.runtime_error(error))
    }

    /// Reconstructs a complete browser baseline after an input binding fence.
    /// Retained UI and presentation state are rebound to the current runtime,
    /// while callback-local transient presentation stays in its original
    /// causal position before the baseline marker.
    fn rebind_outputs(
        &self,
        outputs: Vec<RuntimePublication>,
    ) -> Result<Vec<RuntimePublication>, CsharpProductRuntimeError> {
        // Every binding baseline reconstructs committed state. Callback deltas
        // already precede its frontier and cannot be replayed against it.
        let mut snapshot = self.snapshot_outputs()?;
        for output in outputs {
            if let Some(events) = output.transient_presentation() {
                snapshot.push(events);
            }
        }
        let mut tagged = Vec::with_capacity(snapshot.len() + 2);
        tagged.push(self.binding_output());
        tagged.append(&mut snapshot);
        tagged.push(self.complete_baseline_output());
        Ok(tagged)
    }

    /// Publishes a same-incarnation control fence (pause, resume, control
    /// replace/release, mapping replacement, input-overflow recovery) without
    /// rebuilding the world. The browser keeps its renderer and rebinds input,
    /// UI and feedback owners from the binding. The call's deltas follow the
    /// binding in causal order, and each UI stream's latest projection is
    /// republished under the new binding, in place of the call's own, which
    /// carries the last one. The browser keeps its UI meanwhile.
    pub(crate) fn rebind_in_place(
        &self,
        outputs: Vec<RuntimePublication>,
    ) -> Result<Vec<RuntimePublication>, ProductHostRuntimeError> {
        self.rebind_outputs_in_place(outputs)
            .map_err(|error| self.runtime_error(error))
    }

    pub(crate) fn rebind_outputs_in_place(
        &self,
        outputs: Vec<RuntimePublication>,
    ) -> Result<Vec<RuntimePublication>, CsharpProductRuntimeError> {
        let mut tagged = Vec::with_capacity(outputs.len() + 2);
        tagged.push(self.binding_output());
        tagged.extend(
            outputs
                .into_iter()
                .filter(|output| !matches!(output, RuntimePublication::UiProjection(_))),
        );
        tagged.extend(
            self.services
                .snapshot_ui_projections(ui_binding(&self.lifecycle))
                .into_iter()
                .map(RuntimePublication::UiProjection),
        );
        tagged.push(self.complete_baseline_output());
        Ok(tagged)
    }

    pub(crate) fn complete_baseline_output(&self) -> RuntimePublication {
        RuntimePublication::complete_baseline(input_binding(&self.lifecycle))
    }

    /// After a lost graphics device the renderer gets the whole scene for
    /// another one; the log says either way what became of the picture.
    pub(crate) fn follow_renderer_device(&mut self) {
        let (severity, code, detail) = match self.outputs.device_news() {
            None => return,
            Some(DeviceNews::Another(why)) => {
                self.rebaseline_frames();
                (
                    ProductHostLogSeverity::Warning,
                    "RENDERER_DEVICE_REPLACED",
                    format!(
                        "the graphics device was lost ({why}); the scene is drawn again on another"
                    ),
                )
            }
            Some(DeviceNews::Gone(why)) => (
                ProductHostLogSeverity::Error,
                "RENDERER_DEVICE_LOST",
                format!("nothing is drawn any more: {why}"),
            ),
        };
        let _ = self.diagnostics.publish(
            ProductHostLogEvent::new(
                severity,
                ProductHostLogDisposition::Degraded,
                "csharp-runtime",
                code,
                detail,
            )
            .with_runtime(self.binding()),
        );
    }

    /// Rebuilds the streamed renderer from the committed world. Renderer
    /// work a failed call did not publish would otherwise be missing from it.
    pub(crate) fn rebaseline_frames(&mut self) {
        if !self.outputs.draws() {
            return;
        }
        match self.committed_scene() {
            Ok(baseline) => self.outputs.rebaseline_frames(&self.services, baseline),
            Err(error) => {
                let _ = self.diagnostics.publish(
                    ProductHostLogEvent::new(
                        ProductHostLogSeverity::Warning,
                        ProductHostLogDisposition::Degraded,
                        "csharp-runtime",
                        error.code(),
                        error.detail(),
                    )
                    .with_runtime(self.binding()),
                );
            }
        }
    }
}

/// A call's frame with no operations changes nothing a renderer holds.
pub(crate) fn is_empty_frame(output: &RuntimePublication) -> bool {
    match output {
        RuntimePublication::Frame(frame) => frame.ops.is_empty(),
        RuntimePublication::Presentation(frame) => frame.ops.is_empty(),
        _ => false,
    }
}

/// A finished call's publications, after its settled output jobs go to the
/// host's outputs.
pub(crate) fn call_outputs<O: RuntimeOutputs>(
    host: &O,
    mut output: CsharpEngineCallOutput,
) -> Result<Vec<RuntimePublication>, CsharpProductRuntimeError> {
    host.submit_render_output(std::mem::take(&mut output.render_output));
    service_outputs(output)
}

/// A finished call's committed changes as publications, in the order pages
/// and renderers apply them.
pub fn service_outputs(
    output: CsharpEngineCallOutput,
) -> Result<Vec<RuntimePublication>, CsharpProductRuntimeError> {
    let mut outputs = Vec::new();
    for appearance in output.appearance {
        match appearance {
            CsharpAppearanceCallOutput::Frame(frame) => {
                outputs.push(RuntimePublication::Frame(frame));
            }
            CsharpAppearanceCallOutput::Presentation(frame) => {
                outputs.push(RuntimePublication::Presentation(frame));
            }
        }
    }
    for frame in output.frames {
        outputs.push(RuntimePublication::Frame(frame));
    }
    if let Some(composition) = output.view_composition {
        outputs.push(RuntimePublication::ViewComposition(composition));
    }
    for projection in output.ui {
        outputs.push(RuntimePublication::UiProjection(projection));
    }
    for frame in output.presentation {
        outputs.push(RuntimePublication::Presentation(frame));
    }
    Ok(outputs)
}

/// Adds what a call published to its digest in a recorded or replayed session.
pub(crate) fn digest(outputs: &[RuntimePublication]) {
    if !runtime_replay::digests() {
        return;
    }
    for output in outputs {
        match output {
            RuntimePublication::Frame(frame) => {
                (frame.ops.iter()).for_each(runtime_replay::publish_variant);
            }
            RuntimePublication::Presentation(frame) => {
                (frame.ops.iter()).for_each(runtime_replay::publish_variant);
            }
            RuntimePublication::ViewComposition(view) => runtime_replay::publish("view", view),
            RuntimePublication::UiProjection(projection) => {
                let part = format!("ui {}", projection.stream());
                runtime_replay::publish_fields(&part, projection.value());
            }
            RuntimePublication::Binding { .. } | RuntimePublication::CompleteBaseline { .. } => {}
        }
    }
}
