use super::*;
use product_host_contracts::{ProductHostRendererStatus, ProductHostRendererWidget};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RendererDebugCommand {
    Presentation,
    Read,
    Show,
    Hide,
    Toggle,
    Status,
}

/// Keeps the Engine's renderer-debug vocabulary exact. Product-owned command
/// prefixes continue through the generated callback untouched.
pub(crate) fn renderer_debug_command(command: &str) -> Option<RendererDebugCommand> {
    match command.trim() {
        "engine.renderer" => Some(RendererDebugCommand::Read),
        "engine.renderer.presentation" => Some(RendererDebugCommand::Presentation),
        "engine.renderer.show" => Some(RendererDebugCommand::Show),
        "engine.renderer.hide" => Some(RendererDebugCommand::Hide),
        "engine.renderer.toggle" => Some(RendererDebugCommand::Toggle),
        "engine.renderer.status" => Some(RendererDebugCommand::Status),
        _ => None,
    }
}

pub fn pretty_json(value: &impl serde::Serialize) -> Result<String, ProductHostRuntimeError> {
    serde_json::to_string_pretty(value).map_err(|error| {
        ProductHostRuntimeError::new(
            "CSHARP_RENDERER_DIAGNOSTICS_ENCODE",
            format!("renderer answer could not be encoded: {error}"),
        )
    })
}

impl<O: RuntimeOutputs> CsharpProductRuntime<O> {
    fn execute_renderer_debug(
        &mut self,
        action: RendererDebugCommand,
    ) -> Result<ProductHostDebugResult, ProductHostRuntimeError> {
        match action {
            RendererDebugCommand::Show => self.renderer_metrics_visible = true,
            RendererDebugCommand::Hide => self.renderer_metrics_visible = false,
            RendererDebugCommand::Toggle => {
                self.renderer_metrics_visible = !self.renderer_metrics_visible
            }
            RendererDebugCommand::Presentation
            | RendererDebugCommand::Read
            | RendererDebugCommand::Status => {}
        }
        if action == RendererDebugCommand::Presentation {
            let runtime = serde_json::to_value(self.binding()).unwrap_or_default();
            if let Some(presentation) = self.outputs.renderer_presentation(runtime) {
                return Ok(ProductHostDebugResult::new(
                    true,
                    pretty_json(&presentation)?,
                ));
            }
        }
        let renderer = self.outputs.renderer_statistics();
        let status = ProductHostRendererStatus {
            available: renderer.is_some(),
            widget: ProductHostRendererWidget {
                visible: self.renderer_metrics_visible,
            },
            diagnostic: renderer
                .is_none()
                .then(|| "This runtime has no renderer.".to_owned()),
            renderer,
        };
        let message = pretty_json(&status)?;
        // A read with no renderer is a failed observation for callers.
        // Visibility operations succeed either way, so a mounted widget can
        // show its unavailable state.
        let succeeded = match action {
            RendererDebugCommand::Read => status.available,
            RendererDebugCommand::Show
            | RendererDebugCommand::Hide
            | RendererDebugCommand::Toggle
            | RendererDebugCommand::Status
            | RendererDebugCommand::Presentation => true,
        };
        Ok(ProductHostDebugResult::new(succeeded, message))
    }
}

impl<O: RuntimeOutputs> CsharpProductRuntime<O> {
    pub(crate) fn execute_debug_command(
        &mut self,
        command: &str,
    ) -> Result<ProductHostRuntimeReceipt<ProductHostDebugResult>, ProductHostRuntimeError> {
        if command.split_whitespace().next().is_some_and(|name| {
            matches!(
                name,
                "engine.time" | "engine.time.mode" | "engine.time.advance"
            )
        }) {
            return self.execute_time_debug(command);
        }
        if let Some(result) = self.execute_content_source_debug(command) {
            return Ok(ProductHostRuntimeReceipt::new(result, Vec::new()));
        }
        if let Some(result) = self.execute_options_debug(command) {
            return Ok(ProductHostRuntimeReceipt::new(result, Vec::new()));
        }
        if let Some(result) = self.execute_debris_debug(command) {
            return Ok(ProductHostRuntimeReceipt::new(result, Vec::new()));
        }
        if let Some(result) = self.execute_scene_debug(command) {
            return Ok(ProductHostRuntimeReceipt::new(result, Vec::new()));
        }
        if let Some(answer) = O::execute_debug(self, command) {
            return answer;
        }
        if let Some(action) = renderer_debug_command(command) {
            let result = self.execute_renderer_debug(action)?;
            return Ok(ProductHostRuntimeReceipt::new(result, Vec::new()));
        }
        self.execute_product_debug(command)
    }

    /// Runs a command through the product's debug catalog, as one product
    /// call.
    pub fn execute_product_debug(
        &mut self,
        command: &str,
    ) -> Result<ProductHostRuntimeReceipt<ProductHostDebugResult>, ProductHostRuntimeError> {
        let (execute, release) = (self.api.execute_debug, self.api.release_debug_result);
        self.begin_recorded_call("debug command");
        // A debug command reads what the renderer observed up to now, as an
        // update does (landmark measures, bounds inspections).
        self.outputs.report_frames(&mut self.services);
        self.services.take_in_recorded_reports();

        // Debug commands may use ordinary generated Engine services, and their
        // changes stay like any other call's.
        self.services.begin_call(ui_binding(&self.lifecycle));
        let callback_result = call_debug(execute, release, self.handle, command);
        if let (true, Ok(answer)) = (runtime_replay::digests(), &callback_result) {
            let answer = answer.message();
            match serde_json::from_str(answer) {
                Ok(fields) => runtime_replay::publish_fields("answer", &fields),
                Err(_) => runtime_replay::publish("answer", &answer),
            }
        }
        let finished = self.finish_product_call(callback_result.as_ref().err().cloned());
        self.settle_gameplay_time();
        match (callback_result, finished.failure) {
            (Ok(result), None) => Ok(ProductHostRuntimeReceipt::new(result, finished.outputs)),
            (_, Some(failure)) => {
                // The next receipt carries what the command did publish.
                self.pending_recovery_outputs.extend(finished.outputs);
                Err(self.runtime_error(failure))
            }
            (Err(_), None) => unreachable!("a callback error is the call's failure"),
        }
    }
}
