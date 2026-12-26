//! The rendered-frame route: `GET /__rusty/product/runtime/frames`.
//!
//! When the runtime renders in process, a viewer pulls the frames it draws
//! one request at a time: `?after=<sequence>` answers with the latest frame
//! newer than `sequence`, waiting for one when there is none yet, and `204 No
//! Content` when none arrives in time. There is no history and no replay; a
//! viewer that starts with `after=0` gets the latest frame. A runtime that
//! `rusty dev` replaced numbers its frames from 1 again, so a cursor beyond
//! any frame this runtime numbered is a viewer of the previous one, and is
//! answered as `after=0`. Because a viewer
//! asks for the next frame only when it can take one, a slow viewer skips
//! frames instead of queueing them in socket buffers.
//!
//! `width` and `height` state the size the viewer shows, in its pixels. The
//! renderer draws at the size last stated; a request without one keeps it,
//! and other viewers scale what they receive. A page states its size only
//! when it attaches, resizes or regains focus, so pages of different shapes
//! do not alternate the drawn size. `cssWidth` states the same width in CSS pixels, so
//! `width / cssWidth` is the viewer's device pixel ratio: CSS-pixel
//! presentation (labels, pixel-sized sprites) keeps its size at that ratio.
//!
//! A frame is a fixed little-endian header followed by its payload:
//!
//! | offset | size | field |
//! |---|---|---|
//! | 0 | 4 | magic `RSF1` |
//! | 4 | 4 | header length in bytes (48) |
//! | 8 | 8 | sequence, from 1, increasing per published frame |
//! | 16 | 8 | Engine simulation step the frame shows |
//! | 24 | 4 | width in pixels |
//! | 28 | 4 | height in pixels |
//! | 32 | 1 | payload format: 1 JPEG, 2 RGBA8 sRGB rows top first |
//! | 33 | 1 | flags: bit 0 set while the simulation is held; bit 1 set while a video clip covers the frame |
//! | 34 | 2 | reserved, zero |
//! | 36 | 4 | payload length in bytes |
//! | 40 | 8 | the latest product call the frame shows, numbered as in the page's facts |
//!
//! A reader skips header bytes past the fields it knows, so later fields
//! extend the header without a new magic.

use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

pub const PRODUCT_HOST_FRAMES_PATH: &str = "/__rusty/product/runtime/frames";
/// A tool's capture: `?format=png|rgba[&width=W&height=H]`. It draws one
/// frame at its own size and never counts as a viewer.
pub const PRODUCT_HOST_FRAME_CAPTURE_PATH: &str = "/__rusty/product/runtime/frames/capture";
/// `?update=N`: whether the desktop window shows a picture of product call
/// `N` or a later one, `true` or `false` in JSON, waiting for one when there
/// is none yet. The window's page asks while its UI waits for a picture; a
/// streamed page reads the number in the frame it shows.
pub const PRODUCT_HOST_FRAME_SHOWN_PATH: &str = "/__rusty/product/runtime/frames/shown";
/// How long one request waits for a newer frame before answering 204.
pub const FRAME_REQUEST_WAIT: Duration = Duration::from_secs(1);
pub(crate) const FRAME_MAGIC: &[u8; 4] = b"RSF1";
/// Byte offsets of the little-endian header fields, and the header length.
/// The browser's frame view reads the same offsets, emitted with the wire
/// contracts.
pub(crate) mod header {
    pub const MAGIC: usize = 0;
    /// u32: the header length, so later fields can extend it.
    pub const HEADER_BYTES: usize = 4;
    /// u64
    pub const SEQUENCE: usize = 8;
    /// u64
    pub const STEP: usize = 16;
    /// u32
    pub const WIDTH: usize = 24;
    /// u32
    pub const HEIGHT: usize = 28;
    /// u8: a [`super::ProductHostFrameFormat`].
    pub const FORMAT: usize = 32;
    /// u8: [`super::FLAG_HELD`] and [`super::FLAG_VIDEO`].
    pub const FLAGS: usize = 33;
    /// u32
    pub const PAYLOAD_BYTES: usize = 36;
    /// u64
    pub const UPDATE: usize = 40;
    pub const LEN: usize = 48;
}
pub(crate) const FLAG_HELD: u8 = 1;
/// A frame showing a playing video: the page shows it above its UI.
pub(crate) const FLAG_VIDEO: u8 = 2;
/// Size rendered before any viewer states one.
const DEFAULT_FRAME_SIZE: (u32, u32) = (1920, 1080);
/// A viewer is still watching this long after its last request ended.
const VIEWER_GRACE: Duration = Duration::from_secs(2);
/// A page that watches starts a frame request at least once per
/// [`FRAME_REQUEST_WAIT`], since a request with no newer frame ends then and
/// the page asks again. This leaves room for the round trip.
const WATCHING_WINDOW: Duration = Duration::from_millis(1250);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProductHostFrameFormat {
    Jpeg = 1,
    Rgba8 = 2,
    /// Lossless; captures only.
    Png = 3,
}

/// One rendered frame, before the stream numbers it.
pub struct ProductHostFrame {
    pub width: u32,
    pub height: u32,
    pub format: ProductHostFrameFormat,
    pub held: bool,
    /// A playing video clip covers the frame.
    pub video: bool,
    pub step: u64,
    /// The latest product call it shows, numbered as in the page's facts.
    pub update: u64,
    pub payload: Vec<u8>,
}

/// The latest rendered frame and the viewers asking for newer ones. The
/// runtime's renderer publishes into it; the host's frame route reads it.
#[derive(Default)]
pub struct ProductHostFrameStream {
    state: Mutex<FrameState>,
    changed: Condvar,
    demand_waker: Mutex<Option<Box<dyn Fn() + Send + Sync>>>,
}

#[derive(Default)]
struct FrameState {
    sequence: u64,
    /// Why no frame will follow.
    ended: Option<String>,
    latest: Option<Arc<[u8]>>,
    size: Option<(u32, u32)>,
    pixel_ratio: Option<f32>,
    waiting: usize,
    last_request: Option<Instant>,
    last_request_started: Option<Instant>,
}

impl FrameState {
    fn watched(&self) -> bool {
        self.waiting > 0
            || self
                .last_request
                .is_some_and(|last| last.elapsed() < VIEWER_GRACE)
    }
}

impl ProductHostFrameStream {
    pub fn new() -> Arc<Self> {
        Arc::default()
    }

    /// Called when viewers start watching or ask for a new size, so the
    /// renderer need not poll for demand.
    pub fn set_demand_waker(&self, waker: impl Fn() + Send + Sync + 'static) {
        *self.demand_waker.lock().expect("frame waker lock") = Some(Box::new(waker));
    }

    /// The size to render, or `None` while nobody watches.
    pub fn wanted_size(&self) -> Option<(u32, u32)> {
        let state = self.state();
        state
            .watched()
            .then(|| state.size.unwrap_or(DEFAULT_FRAME_SIZE))
    }

    /// Whether a page watches now: one started a frame request within
    /// [`WATCHING_WINDOW`]. Unlike [`Self::wanted_size`], which keeps drawing
    /// through the viewer grace, this turns false at most that long after the
    /// last page leaves, so a product can stop play promptly.
    pub fn watching(&self) -> bool {
        self.state()
            .last_request_started
            .is_some_and(|started| started.elapsed() < WATCHING_WINDOW)
    }

    /// The device pixel ratio last stated; 1 until a viewer states one.
    pub fn wanted_pixel_ratio(&self) -> f32 {
        self.state().pixel_ratio.unwrap_or(1.0)
    }

    /// Records the device pixel ratio a viewer's request stated.
    pub fn set_viewer_pixel_ratio(&self, ratio: f32) {
        let mut state = self.state();
        if state.pixel_ratio == Some(ratio) {
            return;
        }
        state.pixel_ratio = Some(ratio);
        drop(state);
        if let Some(waker) = &*self.demand_waker.lock().expect("frame waker lock") {
            waker();
        }
    }

    /// Numbers `frame`, makes it the latest, and returns its sequence.
    pub fn publish(&self, frame: ProductHostFrame) -> u64 {
        let mut state = self.state();
        state.sequence += 1;
        let sequence = state.sequence;
        state.latest = Some(encode_frame(sequence, &frame));
        drop(state);
        self.changed.notify_all();
        sequence
    }

    /// No frame will follow, and `why`, for the viewers to be told.
    pub fn end(&self, why: String) {
        self.state().ended = Some(why);
        self.changed.notify_all();
    }

    /// Why no frame will follow, once none will.
    pub fn ended(&self) -> Option<String> {
        self.state().ended.clone()
    }

    /// The latest encoded frame (header and payload) newer than `after`,
    /// waiting up to `timeout` for one. `size` is the size this viewer shows.
    pub fn next_after(
        &self,
        after: u64,
        size: Option<(u32, u32)>,
        timeout: Duration,
    ) -> Option<Arc<[u8]>> {
        let mut state = self.state();
        let after = if after > state.sequence { 0 } else { after };
        let demand_changed = !state.watched() || size.is_some_and(|size| state.size != Some(size));
        if size.is_some() {
            state.size = size;
        }
        state.waiting += 1;
        state.last_request_started = Some(Instant::now());
        if demand_changed {
            drop(state);
            if let Some(waker) = &*self.demand_waker.lock().expect("frame waker lock") {
                waker();
            }
            state = self.state();
        }
        let (mut state, _) = self
            .changed
            .wait_timeout_while(state, timeout, |state| {
                state.sequence <= after && state.ended.is_none()
            })
            .expect("frame stream lock");
        state.waiting -= 1;
        state.last_request = Some(Instant::now());
        (state.sequence > after)
            .then(|| state.latest.clone())
            .flatten()
    }

    fn state(&self) -> MutexGuard<'_, FrameState> {
        self.state.lock().expect("frame stream lock")
    }
}

fn encode_frame(sequence: u64, frame: &ProductHostFrame) -> Arc<[u8]> {
    let mut bytes = vec![0; header::LEN + frame.payload.len()];
    let mut put = |offset: usize, field: &[u8]| {
        bytes[offset..offset + field.len()].copy_from_slice(field);
    };
    put(header::MAGIC, FRAME_MAGIC);
    put(header::HEADER_BYTES, &(header::LEN as u32).to_le_bytes());
    put(header::SEQUENCE, &sequence.to_le_bytes());
    put(header::STEP, &frame.step.to_le_bytes());
    put(header::WIDTH, &frame.width.to_le_bytes());
    put(header::HEIGHT, &frame.height.to_le_bytes());
    put(header::FORMAT, &[frame.format as u8]);
    let flags = if frame.held { FLAG_HELD } else { 0 } | if frame.video { FLAG_VIDEO } else { 0 };
    put(header::FLAGS, &[flags]);
    put(
        header::PAYLOAD_BYTES,
        &(frame.payload.len() as u32).to_le_bytes(),
    );
    put(header::UPDATE, &frame.update.to_le_bytes());
    put(header::LEN, &frame.payload);
    bytes.into()
}

/// A tool's capture request: the frame's size, or the output's when `None`,
/// its payload format, whether it draws what inspection shows, and the
/// inspection view it draws instead of the composition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProductHostCaptureRequest {
    pub size: Option<(u32, u32)>,
    /// [`ProductHostFrameFormat::Png`] or [`ProductHostFrameFormat::Rgba8`].
    pub format: ProductHostFrameFormat,
    /// `overlays=1`: draw the overlays and Debug layer inspection shows.
    pub overlays: bool,
    /// `view=ID`: draw that inspection view.
    pub view: Option<String>,
}

/// One captured frame, numbered by capture rather than by the stream, with
/// the drawn cameras as the inspection commands report them.
pub struct ProductHostCapture {
    pub sequence: u64,
    pub frame: ProductHostFrame,
    /// The backend and the adapter that drew it, as `engine.renderer`'s
    /// `adapter` names them.
    pub adapter: String,
    pub cameras: serde_json::Value,
    /// The inspection view drawn, its camera and the presentation time, for
    /// a capture of one.
    pub view: Option<serde_json::Value>,
    /// The overlay sets drawn and their revisions, for a capture that drew
    /// overlays.
    pub overlays: Option<serde_json::Value>,
}

/// Draws a capture; the runtime supplies it for either render output.
pub type ProductHostFrameCapture =
    Arc<dyn Fn(ProductHostCaptureRequest) -> Result<ProductHostCapture, String> + Send + Sync>;

/// The capture's header and payload, in the streamed frame's layout.
pub(crate) fn encode_capture(capture: &ProductHostCapture) -> Arc<[u8]> {
    encode_frame(capture.sequence, &capture.frame)
}

pub(crate) fn capture_request(path: &str) -> Result<ProductHostCaptureRequest, &'static str> {
    let query = match path.split_once('?') {
        Some((PRODUCT_HOST_FRAME_CAPTURE_PATH, query)) => query,
        None if path == PRODUCT_HOST_FRAME_CAPTURE_PATH => "",
        _ => return Err("unknown capture route"),
    };
    let (mut format, mut width, mut height, mut overlays, mut view) =
        (None, None, None, None, None);
    for pair in query.split('&').filter(|pair| !pair.is_empty()) {
        let (name, value) = pair.split_once('=').ok_or("malformed capture query")?;
        let repeated = match name {
            "format" => format
                .replace(match value {
                    "png" => ProductHostFrameFormat::Png,
                    "rgba" => ProductHostFrameFormat::Rgba8,
                    _ => return Err("capture format is png or rgba"),
                })
                .is_some(),
            "width" | "height" => {
                let side = value
                    .parse::<u32>()
                    .ok()
                    .filter(|value| *value >= 1)
                    .ok_or("frame size must be at least 1 pixel per side")?;
                let slot = if name == "width" {
                    &mut width
                } else {
                    &mut height
                };
                slot.replace(side).is_some()
            }
            "overlays" => overlays
                .replace(match value {
                    "1" | "true" => true,
                    "0" | "false" => false,
                    _ => return Err("capture overlays is 1 or 0"),
                })
                .is_some(),
            "view" => {
                if value.is_empty() {
                    return Err("capture view names an inspection view");
                }
                view.replace(value.to_owned()).is_some()
            }
            _ => return Err("unknown capture query parameter"),
        };
        if repeated {
            return Err("repeated capture query parameter");
        }
    }
    let size = match (width, height) {
        (Some(width), Some(height)) => Some((width, height)),
        (None, None) => None,
        _ => return Err("capture query needs both width and height"),
    };
    Ok(ProductHostCaptureRequest {
        size,
        format: format.unwrap_or(ProductHostFrameFormat::Png),
        overlays: overlays.unwrap_or(false),
        view,
    })
}

/// The product call a page waits to see: `?update=N`.
pub(crate) fn shown_request(path: &str) -> Result<u64, &'static str> {
    path.split_once("?update=")
        .and_then(|(_, update)| update.parse().ok())
        .ok_or("expected ?update=N")
}

/// A viewer's frame request: `?after=N[&width=W&height=H[&cssWidth=C]]`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct FrameRequest {
    pub after: u64,
    pub size: Option<(u32, u32)>,
    /// `width / cssWidth`, when the viewer stated its CSS width.
    pub pixel_ratio: Option<f32>,
}

pub(crate) fn frame_request(path: &str) -> Result<FrameRequest, &'static str> {
    let query = match path.split_once('?') {
        Some((PRODUCT_HOST_FRAMES_PATH, query)) => query,
        None if path == PRODUCT_HOST_FRAMES_PATH => "",
        _ => return Err("unknown frame route"),
    };
    let (mut after, mut width, mut height, mut css_width) = (None, None, None, None);
    for pair in query.split('&').filter(|pair| !pair.is_empty()) {
        let (name, value) = pair.split_once('=').ok_or("malformed frame query")?;
        let value = value
            .parse::<u64>()
            .map_err(|_| "frame query values are integers")?;
        let slot = match name {
            "after" => &mut after,
            "width" => &mut width,
            "height" => &mut height,
            "cssWidth" => &mut css_width,
            _ => return Err("unknown frame query parameter"),
        };
        if slot.replace(value).is_some() {
            return Err("repeated frame query parameter");
        }
    }
    let side = |value: u64| {
        u32::try_from(value)
            .ok()
            .filter(|value| *value >= 1)
            .ok_or("frame size must be at least 1 pixel per side")
    };
    let size = match (width, height) {
        (Some(width), Some(height)) => Some((side(width)?, side(height)?)),
        (None, None) => None,
        _ => return Err("frame query needs both width and height"),
    };
    let pixel_ratio = match (size, css_width) {
        (Some((width, _)), Some(css)) => Some(width as f32 / side(css)? as f32),
        (None, Some(_)) => return Err("cssWidth needs width and height"),
        (_, None) => None,
    };
    Ok(FrameRequest {
        after: after.unwrap_or(0),
        size,
        pixel_ratio,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_capture_request_states_a_whole_size_and_png_or_rgba() {
        let parse =
            |query: &str| capture_request(&format!("{PRODUCT_HOST_FRAME_CAPTURE_PATH}{query}"));
        assert_eq!(
            parse(""),
            Ok(ProductHostCaptureRequest {
                size: None,
                format: ProductHostFrameFormat::Png,
                overlays: false,
                view: None,
            })
        );
        assert_eq!(
            parse("?format=rgba&width=640&height=360"),
            Ok(ProductHostCaptureRequest {
                size: Some((640, 360)),
                format: ProductHostFrameFormat::Rgba8,
                overlays: false,
                view: None,
            })
        );
        assert_eq!(
            parse("?view=side&overlays=1").map(|request| request.view),
            Ok(Some("side".to_owned()))
        );
        assert_eq!(
            parse("?overlays=1").map(|request| request.overlays),
            Ok(true)
        );
        assert!(parse("?overlays=yes").is_err());
        assert!(parse("?format=jpeg").is_err());
        assert!(parse("?width=640").is_err());
        assert!(parse("?width=0&height=1").is_err());
        // The host admits any size; the renderer fits it to its adapter.
        assert_eq!(
            parse("?width=5120&height=2880").map(|request| request.size),
            Ok(Some((5120, 2880)))
        );
        assert!(parse("?format=png&format=png").is_err());
        assert!(parse("?after=3").is_err());
    }

    fn frame(step: u64) -> ProductHostFrame {
        ProductHostFrame {
            width: 2,
            height: 1,
            format: ProductHostFrameFormat::Rgba8,
            held: step.is_multiple_of(2),
            video: step.is_multiple_of(3),
            step,
            update: step + 10,
            payload: vec![step as u8; 8],
        }
    }

    fn sequence(frame: &[u8]) -> u64 {
        u64::from_le_bytes(frame[8..16].try_into().unwrap())
    }

    #[test]
    fn a_frame_is_its_header_then_its_payload() {
        let bytes = encode_frame(7, &frame(4));
        assert_eq!(&bytes[..4], b"RSF1");
        assert_eq!(u32::from_le_bytes(bytes[4..8].try_into().unwrap()), 48);
        assert_eq!(sequence(&bytes), 7);
        assert_eq!(u64::from_le_bytes(bytes[16..24].try_into().unwrap()), 4);
        assert_eq!(u32::from_le_bytes(bytes[24..28].try_into().unwrap()), 2);
        assert_eq!(u32::from_le_bytes(bytes[28..32].try_into().unwrap()), 1);
        assert_eq!(bytes[32], 2);
        assert_eq!(bytes[33], FLAG_HELD);
        assert_eq!(encode_frame(8, &frame(3))[33], FLAG_VIDEO);
        assert_eq!(u32::from_le_bytes(bytes[36..40].try_into().unwrap()), 8);
        assert_eq!(u64::from_le_bytes(bytes[40..48].try_into().unwrap()), 14);
        assert_eq!(&bytes[48..], &[4; 8]);
    }

    #[test]
    fn a_viewer_gets_the_latest_frame_then_only_newer_ones() {
        let stream = ProductHostFrameStream::new();
        assert_eq!(stream.wanted_size(), None);
        stream.publish(frame(1));
        stream.publish(frame(2));
        let first = stream
            .next_after(0, Some((64, 32)), Duration::ZERO)
            .unwrap();
        assert_eq!(sequence(&first), 2);
        assert_eq!(stream.wanted_size(), Some((64, 32)));
        assert!(stream.next_after(2, None, Duration::ZERO).is_none());
        stream.publish(frame(3));
        stream.publish(frame(4));
        let skipped = stream.next_after(2, None, Duration::ZERO).unwrap();
        assert_eq!(sequence(&skipped), 4);
    }

    #[test]
    fn a_stream_that_ended_answers_its_last_frame_then_at_once() {
        let stream = ProductHostFrameStream::new();
        stream.publish(frame(1));
        assert_eq!(stream.ended(), None);
        let waiting = std::thread::spawn({
            let stream = Arc::clone(&stream);
            move || stream.next_after(1, None, Duration::from_secs(60))
        });
        while stream.state().waiting == 0 {
            std::thread::yield_now();
        }
        stream.end("the card stopped".to_owned());
        assert!(waiting.join().unwrap().is_none());
        assert!(stream.next_after(0, None, Duration::ZERO).is_some());
        assert_eq!(stream.ended().as_deref(), Some("the card stopped"));
    }

    #[test]
    fn a_cursor_from_a_replaced_runtime_gets_this_runtimes_latest_frame() {
        let stream = ProductHostFrameStream::new();
        stream.publish(frame(1));
        stream.publish(frame(2));
        // The page last saw frame 8096 of the runtime this one replaced.
        let frame = stream.next_after(8096, None, Duration::ZERO).unwrap();
        assert_eq!(sequence(&frame), 2);
    }

    #[test]
    fn a_waiting_request_takes_the_next_frame_and_wakes_the_renderer() {
        let stream = ProductHostFrameStream::new();
        let woken = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counter = Arc::clone(&woken);
        let publisher = Arc::clone(&stream);
        stream.set_demand_waker(move || {
            counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            publisher.publish(frame(9));
        });
        let next = stream.next_after(0, None, Duration::from_secs(5)).unwrap();
        assert_eq!(sequence(&next), 1);
        assert_eq!(stream.wanted_size(), Some(DEFAULT_FRAME_SIZE));
        // Watching already, at the same size: no second wake.
        assert!(stream.next_after(1, None, Duration::ZERO).is_none());
        assert_eq!(woken.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    #[test]
    fn watching_ends_one_window_after_the_last_request_started() {
        let stream = ProductHostFrameStream::new();
        assert!(!stream.watching());
        assert!(stream.next_after(0, None, Duration::ZERO).is_none());
        assert!(stream.watching());
        std::thread::sleep(WATCHING_WINDOW + Duration::from_millis(50));
        assert!(!stream.watching(), "no request started within the window");
        // The renderer's demand keeps its longer grace.
        assert!(stream.wanted_size().is_some());
    }

    #[test]
    fn frame_query_takes_after_and_both_sides_or_neither() {
        assert_eq!(
            frame_request(PRODUCT_HOST_FRAMES_PATH),
            Ok(FrameRequest {
                after: 0,
                size: None,
                pixel_ratio: None,
            })
        );
        assert_eq!(
            frame_request("/__rusty/product/runtime/frames?after=12&width=1280&height=720"),
            Ok(FrameRequest {
                after: 12,
                size: Some((1280, 720)),
                pixel_ratio: None,
            })
        );
        assert_eq!(
            frame_request(
                "/__rusty/product/runtime/frames?after=3&width=2560&height=1440&cssWidth=1280"
            ),
            Ok(FrameRequest {
                after: 3,
                size: Some((2560, 1440)),
                pixel_ratio: Some(2.0),
            })
        );
        // A 5K display at device pixel ratio 2: the host admits any size;
        // the renderer fits it to what its adapter can draw.
        assert_eq!(
            frame_request(
                "/__rusty/product/runtime/frames?after=4&width=10240&height=5760&cssWidth=5120"
            ),
            Ok(FrameRequest {
                after: 4,
                size: Some((10240, 5760)),
                pixel_ratio: Some(2.0),
            })
        );
        for bad in [
            "/__rusty/product/runtime/frames?cssWidth=1280",
            "/__rusty/product/runtime/frames?width=1280&height=720&cssWidth=0",
            "/__rusty/product/runtime/frames?width=1280",
            "/__rusty/product/runtime/frames?width=0&height=720",
            "/__rusty/product/runtime/frames?after=1&after=2",
            "/__rusty/product/runtime/frames?after=-1",
            "/__rusty/product/runtime/frames?depth=1",
        ] {
            assert!(frame_request(bad).is_err(), "{bad}");
        }
    }
}
