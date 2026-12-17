//! The Engine's video options panel on a product's page: what the desktop
//! host answers at `/__rusty/product/runtime/video-options`. The catalogue,
//! the player's choices and their store are `csharp_product_core`'s. The
//! renderer is another module, so the page's script carries a change to it
//! between the two calls here: change, deliver, report, read.

use std::path::Path;
use std::sync::{Mutex, MutexGuard};

use csharp_product_core::{Display, VideoOptions};
use render_model::RendererSettingsOverrides;

use crate::{exports, renderer};

const NOT_STARTED: &str = "no renderer is started, so there are no video options";

struct Panel {
    options: Option<VideoOptions>,
    /// The latest catalogue, borrowed by the page until the next.
    answered: Vec<u8>,
}

static PANEL: Mutex<Panel> = Mutex::new(Panel {
    options: None,
    answered: Vec::new(),
});

fn panel() -> MutexGuard<'static, Panel> {
    PANEL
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
    panel().options = Some(options);
    choices
}

/// Takes the panel's change, the JSON the desktop host's route takes: the
/// choice is kept and queued for the renderer.
///
/// # Safety
/// `json` is `json_len` readable bytes.
#[no_mangle]
pub unsafe extern "C" fn rusty_web_video_options_change(json: *const u8, json_len: usize) -> i32 {
    let json = unsafe { std::slice::from_raw_parts(json, json_len) };
    let changed = serde_json::from_slice(json)
        .map_err(|error| format!("the change is not JSON: {error}"))
        .and_then(|change| match &panel().options {
            Some(options) => options.change(&change),
            None => Err(NOT_STARTED.to_owned()),
        });
    exports::answer(changed.map(renderer::follow_player_settings))
}

/// The panel's catalogue as JSON, with the values the renderer last
/// reported; readable until the next call here.
///
/// # Safety
/// `bytes` and `len` are writable.
#[no_mangle]
pub unsafe extern "C" fn rusty_web_video_options(bytes: *mut *const u8, len: *mut usize) -> i32 {
    let mut panel = panel();
    let catalogue = panel
        .options
        .as_ref()
        .zip(renderer::settings())
        .map(|(options, settings)| options.catalogue(&settings))
        .ok_or_else(|| NOT_STARTED.to_owned());
    exports::answer(catalogue.map(|catalogue| {
        panel.answered = serde_json::to_vec(&catalogue).unwrap_or_default();
        unsafe {
            *bytes = panel.answered.as_ptr();
            *len = panel.answered.len();
        }
    }))
}
