//! The options routes, each a `GET` of a catalogue and a `POST` of a change:
//!
//! - `/__rusty/product/runtime/player-options`: the player's options, which
//!   the options menu shows (`@rusty-engine/options-menu`).
//! - `/__rusty/product/runtime/video-options`: the renderer settings, which
//!   the video options panel shows (`@rusty-engine/video-options`).
//!
//! This is presentation, not gameplay input: a choice is applied and stored
//! for the install at once, without a product call, so it works while the
//! game is paused. The host only carries the requests; the runtime answers
//! them.

use std::sync::{Arc, Mutex};

pub const PRODUCT_HOST_PLAYER_OPTIONS_PATH: &str = "/__rusty/product/runtime/player-options";
pub const PRODUCT_HOST_VIDEO_OPTIONS_PATH: &str = "/__rusty/product/runtime/video-options";

/// What the page asks.
#[derive(Debug, Clone, PartialEq)]
pub enum ProductHostOptionsRequest {
    /// The catalogue with the values in effect.
    Read,
    /// A change of the player's choices, as the page sent it (JSON).
    Change(serde_json::Value),
}

type Handler =
    Box<dyn Fn(ProductHostOptionsRequest) -> Result<serde_json::Value, String> + Send + Sync>;

/// The runtime's answer to one options route, shared with the host.
#[derive(Default)]
pub struct ProductHostOptions {
    handler: Mutex<Option<Handler>>,
}

impl ProductHostOptions {
    pub fn new() -> Arc<Self> {
        Arc::default()
    }

    /// Answers every request from now on: the catalogue JSON, or why a
    /// change is refused.
    pub fn set_handler(
        &self,
        handler: impl Fn(ProductHostOptionsRequest) -> Result<serde_json::Value, String>
            + Send
            + Sync
            + 'static,
    ) {
        *self
            .handler
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(Box::new(handler));
    }

    /// `None` when no runtime answers (one that draws nothing).
    pub(crate) fn answer(
        &self,
        request: ProductHostOptionsRequest,
    ) -> Option<Result<serde_json::Value, String>> {
        self.handler
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .as_ref()
            .map(|handler| handler(request))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_handler_answers_nothing_and_a_handler_answers_each_request() {
        let options = ProductHostOptions::new();
        assert!(options.answer(ProductHostOptionsRequest::Read).is_none());
        options.set_handler(|request| match request {
            ProductHostOptionsRequest::Read => Ok(serde_json::json!({"options": []})),
            ProductHostOptionsRequest::Change(body) => Err(format!("refused {body}")),
        });
        assert_eq!(
            options.answer(ProductHostOptionsRequest::Read),
            Some(Ok(serde_json::json!({"options": []})))
        );
        assert_eq!(
            options.answer(ProductHostOptionsRequest::Change(serde_json::json!(1))),
            Some(Err("refused 1".to_owned()))
        );
    }
}
