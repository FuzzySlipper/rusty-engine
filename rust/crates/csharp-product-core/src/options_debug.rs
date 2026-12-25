//! The player's options as Engine live-debug commands: what the options menu
//! shows and what it sends, for an agent or a test without the page.
use super::*;

const READ_COMMAND: &str = "engine.options";
const CHANGE_COMMAND: &str = "engine.options.change";

impl<O: RuntimeOutputs> CsharpProductRuntime<O> {
    /// Answers `engine.options` and `engine.options.change <change>`, where
    /// `change` is the JSON the menu's route takes; none for any other
    /// command.
    pub(super) fn execute_options_debug(&self, command: &str) -> Option<ProductHostDebugResult> {
        let command = command.trim();
        let (name, change) = command
            .split_once(char::is_whitespace)
            .unwrap_or((command, ""));
        let options = self.services.player_options();
        let asked = match name {
            READ_COMMAND => Ok(None),
            CHANGE_COMMAND => serde_json::from_str(change)
                .map_err(|error| {
                    format!(
                        "Usage: {CHANGE_COMMAND} {{\"choose\": {{\"id\": NAME, \"value\": VALUE}}}}, or another change the menu makes: {error}"
                    )
                })
                .and_then(|change| options.change(&change)),
            _ => return None,
        };
        Some(match asked {
            Ok(asked) => ProductHostDebugResult::new(true, options.answer(asked).to_string()),
            Err(refusal) => ProductHostDebugResult::new(false, refusal),
        })
    }
}
