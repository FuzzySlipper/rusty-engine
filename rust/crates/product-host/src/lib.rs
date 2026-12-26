//! The runtime's HTTP host on the desktop, for both outputs: it serves the product's UI page
//! (the browser shell streaming frames, or the desktop window's Chromium
//! page), the page's input and lifecycle requests, the SSE output bus, and
//! the realtime scheduler with its input mailbox. A shipped window-mode
//! product runs it too.
//!
//! Development facilities and how each is enabled:
//! - `debug/catalog`, `debug/execute` and `diagnostics/read`: `--live-debug`
//!   (`server.liveDebug`);
//! - asset reload (`ProductHostAssetReload`): only under the `rusty dev`
//!   supervisor;
//! - the `frames` route: stream output only; the window streams nothing;
//! - `frames/shown`: window output only, for the window's page;
//! - `frames/capture`, `control/claim` and `control/release`: tools and
//!   harnesses, answered in every output;
//! - a LAN bind: an explicit `bindHost`.
//!
//! The routes answered without `--live-debug` are listed in `host.rs`'s
//! tests, so a new one is added deliberately.
//!
//! This is deliberately a small HTTP/1.1 implementation rather than a product
//! network service. It defaults to `127.0.0.1`; an explicit trusted bind may
//! expose the same closed same-origin route vocabulary to a LAN. The native
//! product remains the concrete runtime owner: every operation is a direct,
//! serialized trait call and returns its own bounded output batch. The host
//! stores neither gameplay callbacks nor product state. What the two say to
//! each other is `product-host-contracts`, which every host shares.
//!
//! The implementation uses `std::net` instead of a general HTTP framework so
//! its trust boundary is auditable in one module. It supports only HTTP/1.1
//! request lines, fixed `Content-Length` POST bodies, and one SSE response;
//! it rejects connection reuse, chunked transfer, CORS, cookies, arbitrary
//! methods, arbitrary routes, and implicit non-loopback binds.
//!
//! Unsafe code is denied everywhere but the scheduler's one Windows call
//! that raises its thread's priority (`host::run_updates_above_normal`).

#![deny(unsafe_code)]

mod activity;
mod audio;
mod bundle;
mod frames;
mod host;
mod options;
#[cfg(test)]
mod typescript;
mod window_page;

pub use activity::ProductHostActivity;
pub use audio::{
    ProductHostAudioStream, PRODUCT_HOST_AUDIO_CHANNELS, PRODUCT_HOST_AUDIO_PATH,
    PRODUCT_HOST_AUDIO_SAMPLE_RATE,
};
pub use bundle::{
    ProductHostBootstrapEngine, ProductHostBootstrapInput, ProductHostBootstrapProduct,
    ProductHostBootstrapRenderer, ProductHostBootstrapUi, ProductHostBootstrapUiProjection,
    ProductHostBrowserBootstrap, ProductHostBundle, ProductHostBundleEntry, ProductHostCursorMode,
    ProductHostPresentationAspect, PRODUCT_HOST_BOOTSTRAP_PATH, PRODUCT_HOST_INDEX_PATH,
    PRODUCT_UI_PREFIX,
};
pub use frames::{
    ProductHostCapture, ProductHostCaptureRequest, ProductHostFrame, ProductHostFrameCapture,
    ProductHostFrameFormat, ProductHostFrameStream, FRAME_REQUEST_WAIT, PRODUCT_HOST_FRAMES_PATH,
    PRODUCT_HOST_FRAME_CAPTURE_PATH, PRODUCT_HOST_FRAME_SHOWN_PATH,
};
pub use host::{
    ProductHost, ProductHostAssetReload, ProductHostConfig, ProductHostWindowInput,
    RunningProductHost, PRODUCT_HOST_PRESENTATION_PATH, PRODUCT_HOST_RUNTIME_BASE_PATH,
};
pub use options::{
    ProductHostOptions, ProductHostOptionsRequest, PRODUCT_HOST_PLAYER_OPTIONS_PATH,
};
pub use window_page::ProductHostWindowPage;

/// Upper bound for one HTTP request header block, including its terminator.
pub const MAX_REQUEST_HEADER_BYTES: usize = 16 * 1024;
/// Upper bound for one JSON request body or emitted JSON response body.
pub const MAX_REQUEST_BODY_BYTES: usize = 512 * 1024;
/// Unsent output events one SSE subscriber may hold. A subscriber that falls
/// this far behind is closed and reconnects for a fresh baseline.
pub const MAX_SUBSCRIBER_QUEUE_EVENTS: usize = 256;
/// Upper bound for live accepted TCP connections, including SSE clients.
pub const MAX_CONNECTIONS: usize = 32;
/// Upper bound for simultaneous SSE subscribers.
pub const MAX_SSE_SUBSCRIBERS: usize = 8;
