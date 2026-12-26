//! The renderer settings on a product's page, for its options menu. The
//! catalogue, the player's choices and their store are
//! `csharp_product_core`'s. The renderer is another module, so the page's
//! script carries a change to it between the menu's two calls: change,
//! deliver, report, read.

use std::path::Path;
use std::sync::{Mutex, MutexGuard};

use csharp_product_core::{Display, VideoOptions};
use serde_json::Value;

use render_model::{RendererSettingsOverrides, SceneKinds};

use crate::renderer;

const NOT_STARTED: &str = "no renderer is started, so there are no video options";

static OPTIONS: Mutex<Option<VideoOptions>> = Mutex::new(None);

fn options() -> MutexGuard<'static, Option<VideoOptions>> {
    OPTIONS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The choices kept under `persistence_root`, for the renderer to start
/// with. Without a root, or with one that is not `lasting`, a change lasts
/// as long as the page.
pub(crate) fn open(persistence_root: Option<&Path>, lasting: bool) -> RendererSettingsOverrides {
    let mut options = VideoOptions::open(persistence_root, Display::Page);
    if !lasting {
        options = options.for_session();
    }
    let choices = options.choices();
    *self::options() = Some(options);
    choices
}

/// Remembers what the renderer has drawn, for the menu of a later start.
pub(crate) fn follow_scene(drawn: SceneKinds) {
    if let Some(options) = &*options() {
        options.follow_scene(drawn);
    }
}

fn change(change: &Value) -> Result<(), String> {
    let choices = match &*options() {
        Some(options) => options.change(change)?,
        None => return Err(NOT_STARTED.to_owned()),
    };
    renderer::follow_player_settings(choices);
    Ok(())
}

/// The options menu's part of the picture (`PlayerOptions::show_picture`).
/// After a change its values are those before it, until the renderer has it
/// and reports.
pub(crate) fn answer(asked: Option<&Value>) -> Result<Value, String> {
    if let Some(asked) = asked {
        change(asked)?;
    }
    let options = options();
    let started = options.as_ref().zip(renderer::settings());
    started
        .map(|(options, settings)| options.catalogue(&settings))
        .ok_or_else(|| NOT_STARTED.to_owned())
}
