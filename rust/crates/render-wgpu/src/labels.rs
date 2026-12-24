//! Billboard labels: `PresentationOp::Billboard` drawn by wgpu.
//!
//! A label's content is rasterized on the CPU when it is created or updated,
//! into an image laid out with CSS box rules (font size = `height_pixels`,
//! line height 1.2, the structured indicator's flex column), then uploaded as
//! one texture. Each primary view projects the anchors, applies the labels'
//! visibility and layout policy, and draws
//! the images as screen-space quads:
//!
//! - `DepthTested` and `Occluded` labels draw after the world pass, before the
//!   viewmodel. `DepthTested` depth-tests every pixel against the scene;
//!   `Occluded` hides the whole label when the scene covers its anchor (the
//!   anchor's depth is sampled in the vertex shader).
//! - `AlwaysOnTop` labels draw after the viewmodel, over everything.
//!
//! `DepthTested` and `Occluded` labels are in the world: the view's
//! volumetric and distance fog hide them as they hide a sprite at their anchor. One that its layout
//! holds at the view's edge, for an anchor outside it, shows through, as an
//! `AlwaysOnTop` one does.
//!
//! Output captures and offscreen composition targets draw no labels.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use glam::{Vec3, Vec4};
use render_presentation::{
    BillboardAlignment, BillboardAnchor, BillboardContent, BillboardDescriptor,
    BillboardEdgeBehavior, BillboardFontRef, BillboardHandle, BillboardIndicator, BillboardLayer,
    BillboardLayoutPolicy, BillboardLayoutSizing, BillboardMeter, BillboardMeterFillDirection,
    BillboardOverlapBehavior, BillboardProjectionOp, BillboardTemplateArgument,
    BillboardTextureRef, MAX_LABEL_SIDE_PIXELS,
};

use crate::camera::CameraMatrices;
use crate::depth;
use crate::frame::PixelRect;
use crate::particles::EntityPositions;
use crate::pipelines::{standard, Layouts};
use crate::resources::{self, DecodedImage, ResourceSource};
use crate::shaders::{Entry, Features};
use crate::target::{ColorTarget, TargetView};
use crate::Renderer;

/// Every system family resolves to this bundled face (`fonts/LICENSE`).
const DEFAULT_FONT: &[u8] = include_bytes!("../fonts/DejaVuSans.ttf");
/// CSS `line-height: 1.2` for every label.
const LINE_HEIGHT: f32 = 1.2;
/// The `border-radius` of text, value and icon labels.
const LABEL_RADIUS_PIXELS: f32 = 4.0;
/// Meter rows are `height: 0.5em` with a 1px border.
const METER_HEIGHT_EM: f32 = 0.5;
const BORDER_PIXELS: f32 = 1.0;
/// The meter segment divider colour.
const SEGMENT_DIVIDER: [f32; 4] = [0.0, 0.0, 0.0, 0.72];
/// At most this many structured labels are laid out per view.
const MAX_VISIBLE_STRUCTURED: usize = 256;
/// A placement closer than this to the previous one keeps the previous one.
const PLACEMENT_HYSTERESIS_PIXELS: f32 = 0.5;
const SCALE_HYSTERESIS: f32 = 0.005;
/// Smallest upward step when stacking overlapping labels.
const STACK_MIN_STEP_PIXELS: f32 = 4.0;

/// A rasterized label: straight-alpha sRGB RGBA8 rows. Empty when its font
/// or icon failed to load.
#[derive(Default)]
pub(crate) struct LabelImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

pub(crate) struct ActiveLabel {
    pub descriptor: BillboardDescriptor,
    /// The anchor's world position, resolved on apply and on each effects
    /// advance; `None` while an entity anchor is unavailable.
    pub anchor: Option<Vec3>,
    pub image: LabelImage,
    /// Structured placement kept across frames for hysteresis.
    pub placement: Option<(f32, f32, f32)>,
    /// The uploaded image; `None` until drawn after a change.
    texture: Option<wgpu::BindGroup>,
}

pub(crate) struct Labels {
    pub active: BTreeMap<BillboardHandle, ActiveLabel>,
    fonts: HashMap<String, Arc<fontdue::Font>>,
    icons: HashMap<String, Arc<DecodedImage>>,
    default_font: Option<Arc<fontdue::Font>>,
    gpu: Option<LabelGpu>,
    /// Target pixels per CSS pixel (`Renderer::set_pixel_ratio`). Labels are
    /// authored in CSS pixels and rasterized at this ratio.
    pixel_ratio: f32,
    /// The device's `max_texture_dimension_2d`: a label's side in texels.
    max_extent: u32,
}

impl Labels {
    pub fn new(max_extent: u32) -> Self {
        Self {
            active: BTreeMap::new(),
            fonts: HashMap::new(),
            icons: HashMap::new(),
            default_font: None,
            gpu: None,
            pixel_ratio: 1.0,
            max_extent,
        }
    }

    pub fn pixel_ratio(&self) -> f32 {
        self.pixel_ratio
    }

    /// Rasterize every label again at `ratio`, from the fonts and icons their
    /// creation already loaded.
    pub fn set_pixel_ratio(&mut self, ratio: f32) {
        if ratio == self.pixel_ratio {
            return;
        }
        self.pixel_ratio = ratio;
        let handles: Vec<_> = self.active.keys().copied().collect();
        for handle in handles {
            let descriptor = self.active[&handle].descriptor.clone();
            let image = self
                .rasterize(&descriptor, &resources::NoResources)
                .unwrap_or_default();
            let label = self.active.get_mut(&handle).expect("an active label");
            label.image = image;
            label.texture = None;
        }
    }

    fn default_font(&mut self) -> Result<Arc<fontdue::Font>, String> {
        if let Some(font) = &self.default_font {
            return Ok(font.clone());
        }
        let font = Arc::new(fontdue::Font::from_bytes(DEFAULT_FONT, Default::default())?);
        self.default_font = Some(font.clone());
        Ok(font)
    }

    /// Apply one billboard op. Engine Presentation's `BillboardProjector`
    /// admitted it against the same retained set, so handles and patched
    /// descriptors are consistent; what can fail here is loading a font or
    /// icon. A label that fails keeps its descriptor, drawing nothing until an
    /// update realizes it.
    pub fn apply(
        &mut self,
        op: &BillboardProjectionOp,
        resources: &dyn ResourceSource,
        entities: EntityPositions<'_>,
    ) -> Result<(), String> {
        let (handle, descriptor) = match op {
            BillboardProjectionOp::Create { handle, descriptor } => (*handle, descriptor.clone()),
            BillboardProjectionOp::Update { handle, patch } => {
                let Some(current) = self.active.get(handle) else {
                    return Err("billboard handle is not active in this renderer".to_owned());
                };
                (*handle, current.descriptor.clone().patched(patch))
            }
            BillboardProjectionOp::Destroy { handle } => {
                self.active.remove(handle);
                return Ok(());
            }
        };
        // Doom updates its indicator every frame; only what the image shows
        // needs a new raster.
        if let Some(label) = self.active.get_mut(&handle).filter(|label| {
            same_image(&label.descriptor, &descriptor) && !label.image.rgba.is_empty()
        }) {
            label.anchor = resolve_anchor(&descriptor.anchor, entities);
            label.descriptor = descriptor;
            return Ok(());
        }
        let rasterized = self.rasterize(&descriptor, resources);
        let placement = self.active.get(&handle).and_then(|label| label.placement);
        let (image, result) = match rasterized {
            Ok(image) => (image, Ok(())),
            Err(error) => (LabelImage::default(), Err(error)),
        };
        self.active.insert(
            handle,
            ActiveLabel {
                anchor: resolve_anchor(&descriptor.anchor, entities),
                descriptor,
                image,
                placement,
                texture: None,
            },
        );
        result
    }

    /// Re-resolve entity anchors from the Engine's current positions.
    pub fn refresh_anchors(&mut self, entities: EntityPositions<'_>) {
        for label in self.active.values_mut() {
            if matches!(
                label.descriptor.anchor,
                BillboardAnchor::EntityAttached { .. }
            ) {
                label.anchor = resolve_anchor(&label.descriptor.anchor, entities);
            }
        }
    }

    fn rasterize(
        &mut self,
        descriptor: &BillboardDescriptor,
        resources: &dyn ResourceSource,
    ) -> Result<LabelImage, String> {
        let font = self.font(&descriptor.font, resources)?;
        let size = descriptor.height_pixels;
        let raster = Raster {
            scale: self.pixel_ratio,
            max_extent: self.max_extent,
        };
        match &descriptor.content {
            BillboardContent::Text {
                fallback_text,
                arguments,
                ..
            } => {
                let text = fill_template(fallback_text, arguments);
                Ok(text_label(&font, size, &text, descriptor, None, raster))
            }
            BillboardContent::Value {
                fallback_label,
                value,
                fallback_unit,
                ..
            } => {
                let unit = fallback_unit.as_deref().unwrap_or("");
                let text = if unit.is_empty() {
                    format!("{fallback_label}: {value}")
                } else {
                    format!("{fallback_label}: {value} {unit}")
                };
                Ok(text_label(&font, size, &text, descriptor, None, raster))
            }
            BillboardContent::Icon {
                texture,
                fallback_alt,
                ..
            } => {
                let icon = self.icon(texture, resources)?;
                Ok(text_label(
                    &font,
                    size,
                    fallback_alt,
                    descriptor,
                    Some(&icon),
                    raster,
                ))
            }
            BillboardContent::Structured { indicator } => {
                let mut icons = HashMap::new();
                for texture in indicator.icon.iter().chain(
                    indicator
                        .status_cues
                        .iter()
                        .filter_map(|cue| cue.icon.as_ref()),
                ) {
                    icons.insert(texture.identity.clone(), self.icon(texture, resources)?);
                }
                Ok(structured_label(
                    &font, size, indicator, descriptor, &icons, raster,
                ))
            }
        }
    }

    fn font(
        &mut self,
        font: &BillboardFontRef,
        resources: &dyn ResourceSource,
    ) -> Result<Arc<fontdue::Font>, String> {
        let BillboardFontRef::Asset {
            asset, identity, ..
        } = font
        else {
            // No system font lookup: every family draws with the bundled face.
            return self.default_font();
        };
        if let Some(font) = self.fonts.get(identity) {
            return Ok(font.clone());
        }
        let bytes = resources
            .bytes(asset)
            .ok_or_else(|| format!("fontLoadFailed: font resource {asset} is unavailable"))?;
        // An asset font is admitted only as `.woff2`.
        let face =
            wuff::decompress_woff2(&bytes).map_err(|error| format!("fontLoadFailed: {error:?}"))?;
        let font = Arc::new(
            fontdue::Font::from_bytes(face, Default::default())
                .map_err(|error| format!("fontLoadFailed: {error}"))?,
        );
        self.fonts.insert(identity.clone(), font.clone());
        Ok(font)
    }

    fn icon(
        &mut self,
        texture: &BillboardTextureRef,
        resources: &dyn ResourceSource,
    ) -> Result<Arc<DecodedImage>, String> {
        if let Some(icon) = self.icons.get(&texture.identity) {
            return Ok(icon.clone());
        }
        let identity = format!(
            "texture-resource/{}",
            texture
                .identity
                .strip_prefix("sha256:")
                .unwrap_or(&texture.identity)
        );
        // The resource identity the texture was admitted under, as for
        // particle textures; `asset` names the texture definition.
        let bytes = resources.bytes(&identity).ok_or_else(|| {
            format!(
                "iconLoadFailed: icon resource {} is unavailable",
                texture.asset
            )
        })?;
        let icon = Arc::new(
            resources::decode_png(&bytes).map_err(|error| format!("iconLoadFailed: {error}"))?,
        );
        self.icons.insert(texture.identity.clone(), icon.clone());
        Ok(icon)
    }
}

/// `text` with each `{name}` replaced by the first argument of that name's
/// value, in one pass over `text`: a value is not searched again, as
/// replacing argument by argument did, so values holding other arguments'
/// placeholders cannot grow the text exponentially.
fn fill_template(text: &str, arguments: &[BillboardTemplateArgument]) -> String {
    if arguments.is_empty() {
        return text.to_owned();
    }
    let mut filled = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(open) = rest.find('{') {
        filled.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        // No `}` after this `{`: none after any later one either.
        let Some(close) = after.find('}') else {
            filled.push('{');
            rest = after;
            break;
        };
        let name = &after[..close];
        match arguments.iter().find(|argument| argument.name == name) {
            Some(argument) => {
                filled.push_str(&argument.value);
                rest = &after[close + 1..];
            }
            None => {
                filled.push('{');
                rest = after;
            }
        }
    }
    filled.push_str(rest);
    filled
}

/// Whether two descriptors rasterize to the same image.
fn same_image(a: &BillboardDescriptor, b: &BillboardDescriptor) -> bool {
    a.content == b.content
        && a.font == b.font
        && a.height_pixels == b.height_pixels
        && a.color == b.color
        && a.background == b.background
}

fn resolve_anchor(anchor: &BillboardAnchor, entities: EntityPositions<'_>) -> Option<Vec3> {
    match anchor {
        BillboardAnchor::World { position } => Some(crate::convert::vec3(*position)),
        BillboardAnchor::EntityAttached { entity, offset } => entities(*entity)
            .map(|position| crate::convert::vec3(position) + crate::convert::vec3(*offset)),
    }
}

// ── Rasterizing ─────────────────────────────────────────────────────────────

/// A straight-alpha canvas in sRGB space, composited source-over as a browser
/// composites its page. Callers draw in CSS pixels; the canvas holds `scale`
/// pixels per CSS pixel, as a browser rasterizes at its device pixel ratio.
struct Canvas {
    width: u32,
    height: u32,
    scale: f32,
    pixels: Vec<[f32; 4]>,
}

impl Canvas {
    /// A canvas `width` × `height` CSS pixels at `raster.scale`, each side
    /// at most `MAX_LABEL_SIDE_PIXELS` and the device's texture limit: past
    /// the limit the label's upload is a wgpu validation panic (and a 1e30
    /// px indicator a canvas of u32::MAX columns), and past the budget a
    /// 32768 px side was a 16 GiB canvas, so a very long text or a very
    /// wide indicator draws what fits.
    fn new(width: f32, height: f32, raster: Raster) -> Self {
        let limit = raster.max_extent.clamp(1, MAX_LABEL_SIDE_PIXELS);
        let side = |length: f32| ((length * raster.scale).ceil().max(1.0) as u32).min(limit);
        let (width, height) = (side(width), side(height));
        Self {
            width,
            height,
            scale: raster.scale,
            pixels: vec![[0.0; 4]; width as usize * height as usize],
        }
    }

    /// The canvas's extent in CSS pixels.
    fn bounds(&self) -> Rect {
        Rect {
            x: 0.0,
            y: 0.0,
            width: self.width as f32 / self.scale,
            height: self.height as f32 / self.scale,
        }
    }

    fn blend(&mut self, x: i32, y: i32, color: [f32; 4], coverage: f32) {
        if x < 0 || y < 0 || x as u32 >= self.width || y as u32 >= self.height {
            return;
        }
        let source = color[3] * coverage.clamp(0.0, 1.0);
        if source <= 0.0 {
            return;
        }
        let pixel = &mut self.pixels[y as usize * self.width as usize + x as usize];
        let alpha = source + pixel[3] * (1.0 - source);
        for channel in 0..3 {
            pixel[channel] =
                (color[channel] * source + pixel[channel] * pixel[3] * (1.0 - source)) / alpha;
        }
        pixel[3] = alpha;
    }

    /// The canvas pixels `rect` (in canvas pixels) covers: columns, rows. A
    /// rect far wider than the canvas walks only the canvas, not billions of
    /// pixels that blend nothing.
    fn covered(&self, rect: Rect) -> (std::ops::Range<i32>, std::ops::Range<i32>) {
        let span = |start: f32, length: f32, extent: u32| {
            start.floor().max(0.0) as i32..(start + length).ceil().min(extent as f32) as i32
        };
        (
            span(rect.x, rect.width, self.width),
            span(rect.y, rect.height, self.height),
        )
    }

    /// Fill a rectangle, rounded by `radius`, antialiased at its edges.
    fn fill_rounded(&mut self, rect: Rect, radius: f32, color: [f32; 4]) {
        let (rect, radius) = (rect.scaled(self.scale), radius * self.scale);
        if color[3] <= 0.0 || rect.width <= 0.0 || rect.height <= 0.0 {
            return;
        }
        let radius = radius.min(rect.width / 2.0).min(rect.height / 2.0).max(0.0);
        let (columns, rows) = self.covered(rect);
        for y in rows {
            for x in columns.clone() {
                let coverage = rounded_coverage(rect, radius, x as f32 + 0.5, y as f32 + 0.5);
                self.blend(x, y, color, coverage);
            }
        }
    }

    /// Stroke a 1px border inside a rounded rectangle.
    fn stroke_rounded(&mut self, rect: Rect, radius: f32, color: [f32; 4]) {
        if color[3] <= 0.0 {
            return;
        }
        let (rect, radius) = (rect.scaled(self.scale), radius * self.scale);
        let border = BORDER_PIXELS * self.scale;
        let inner = rect.inset(border);
        let inner_radius = (radius - border).max(0.0);
        let outer_radius = radius.min(rect.width / 2.0).min(rect.height / 2.0).max(0.0);
        let (columns, rows) = self.covered(rect);
        for y in rows {
            for x in columns.clone() {
                let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                let coverage = rounded_coverage(rect, outer_radius, px, py)
                    - rounded_coverage(inner, inner_radius, px, py);
                self.blend(x, y, color, coverage);
            }
        }
    }

    /// Draw an image scaled into `rect` (bilinear), as CSS draws an image or
    /// a background at a given size.
    fn draw_image(&mut self, image: &DecodedImage, rect: Rect) {
        let rect = rect.scaled(self.scale);
        if image.width == 0 || image.height == 0 || rect.width <= 0.0 || rect.height <= 0.0 {
            return;
        }
        let sample = |sx: f32, sy: f32| -> [f32; 4] {
            let x = (sx - 0.5).clamp(0.0, (image.width - 1) as f32);
            let y = (sy - 0.5).clamp(0.0, (image.height - 1) as f32);
            let (x0, y0) = (x.floor() as u32, y.floor() as u32);
            let (x1, y1) = (
                (x0 + 1).min(image.width - 1),
                (y0 + 1).min(image.height - 1),
            );
            let (fx, fy) = (x - x0 as f32, y - y0 as f32);
            let texel = |tx: u32, ty: u32| {
                let offset = (ty as usize * image.width as usize + tx as usize) * 4;
                std::array::from_fn::<f32, 4, _>(|c| f32::from(image.rgba[offset + c]) / 255.0)
            };
            let (a, b, c, d) = (texel(x0, y0), texel(x1, y0), texel(x0, y1), texel(x1, y1));
            std::array::from_fn(|channel| {
                let top = a[channel] + (b[channel] - a[channel]) * fx;
                let bottom = c[channel] + (d[channel] - c[channel]) * fx;
                top + (bottom - top) * fy
            })
        };
        let (columns, rows) = self.covered(rect);
        for y in rows {
            for x in columns.clone() {
                let u = (x as f32 + 0.5 - rect.x) / rect.width * image.width as f32;
                let v = (y as f32 + 0.5 - rect.y) / rect.height * image.height as f32;
                if u < 0.0 || v < 0.0 || u > image.width as f32 || v > image.height as f32 {
                    continue;
                }
                self.blend(x, y, sample(u, v), 1.0);
            }
        }
    }

    /// Draw one line of text with its line box's top at `top`.
    fn draw_text(
        &mut self,
        font: &fontdue::Font,
        size: f32,
        text: &str,
        left: f32,
        top: f32,
        color: [f32; 4],
    ) {
        let (size, left, top) = (size * self.scale, left * self.scale, top * self.scale);
        let baseline = top + baseline_offset(font, size);
        let mut pen = left;
        let mut previous = None;
        for character in text.chars() {
            if let Some(previous) = previous {
                pen += font
                    .horizontal_kern(previous, character, size)
                    .unwrap_or(0.0);
            }
            let (metrics, coverage) = font.rasterize(character, size);
            let origin_x = pen.round() as i32 + metrics.xmin;
            let origin_y = (baseline.round() as i32) - metrics.ymin - metrics.height as i32;
            for row in 0..metrics.height {
                for column in 0..metrics.width {
                    let value = coverage[row * metrics.width + column];
                    if value > 0 {
                        self.blend(
                            origin_x + column as i32,
                            origin_y + row as i32,
                            color,
                            f32::from(value) / 255.0,
                        );
                    }
                }
            }
            pen += metrics.advance_width;
            previous = Some(character);
        }
    }

    fn into_image(self, opacity: f32) -> LabelImage {
        let rgba = self
            .pixels
            .iter()
            .flat_map(|pixel| {
                let alpha = (pixel[3] * opacity).clamp(0.0, 1.0);
                [
                    (pixel[0].clamp(0.0, 1.0) * 255.0).round() as u8,
                    (pixel[1].clamp(0.0, 1.0) * 255.0).round() as u8,
                    (pixel[2].clamp(0.0, 1.0) * 255.0).round() as u8,
                    (alpha * 255.0).round() as u8,
                ]
            })
            .collect();
        LabelImage {
            width: self.width,
            height: self.height,
            rgba,
        }
    }
}

/// How a label rasterizes: target pixels per CSS pixel and the device's
/// largest texture side.
#[derive(Clone, Copy)]
struct Raster {
    scale: f32,
    max_extent: u32,
}

#[derive(Clone, Copy)]
struct Rect {
    x: f32,
    y: f32,
    width: f32,
    height: f32,
}

impl Rect {
    fn scaled(self, by: f32) -> Self {
        Self {
            x: self.x * by,
            y: self.y * by,
            width: self.width * by,
            height: self.height * by,
        }
    }

    fn inset(self, by: f32) -> Self {
        Self {
            x: self.x + by,
            y: self.y + by,
            width: (self.width - 2.0 * by).max(0.0),
            height: (self.height - 2.0 * by).max(0.0),
        }
    }
}

/// Coverage of a pixel centre by a rounded rectangle, 1px antialiased.
fn rounded_coverage(rect: Rect, radius: f32, px: f32, py: f32) -> f32 {
    if rect.width <= 0.0 || rect.height <= 0.0 {
        return 0.0;
    }
    let half = (rect.width / 2.0, rect.height / 2.0);
    let centre = (rect.x + half.0, rect.y + half.1);
    let qx = (px - centre.0).abs() - (half.0 - radius);
    let qy = (py - centre.1).abs() - (half.1 - radius);
    let outside = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt() + qx.max(qy).min(0.0) - radius;
    (0.5 - outside).clamp(0.0, 1.0)
}

/// Distance from a CSS line box's top to its baseline: half-leading plus the
/// ascent, with the line box `LINE_HEIGHT` × the font size.
fn baseline_offset(font: &fontdue::Font, size: f32) -> f32 {
    let (ascent, descent) = font
        .horizontal_line_metrics(size)
        .map_or((size * 0.8, -size * 0.2), |metrics| {
            (metrics.ascent, metrics.descent)
        });
    (LINE_HEIGHT * size - (ascent - descent)) / 2.0 + ascent
}

fn text_width(font: &fontdue::Font, size: f32, text: &str) -> f32 {
    let mut width = 0.0;
    let mut previous = None;
    for character in text.chars() {
        if let Some(previous) = previous {
            width += font
                .horizontal_kern(previous, character, size)
                .unwrap_or(0.0);
        }
        width += font.metrics(character, size).advance_width;
        previous = Some(character);
    }
    width
}

/// Text, value and icon labels: one nowrap line of text on the background,
/// radius 4px. An icon label draws its image behind its alternative text,
/// fitted and centred, as an element background.
fn text_label(
    font: &fontdue::Font,
    size: f32,
    text: &str,
    descriptor: &BillboardDescriptor,
    icon: Option<&DecodedImage>,
    raster: Raster,
) -> LabelImage {
    let width = text_width(font, size, text);
    let height = LINE_HEIGHT * size;
    let mut canvas = Canvas::new(width, height, raster);
    let bounds = canvas.bounds();
    canvas.fill_rounded(bounds, LABEL_RADIUS_PIXELS, descriptor.background);
    if let Some(icon) = icon {
        canvas.draw_image(icon, contain(icon, bounds, Fit::Centre));
    }
    canvas.draw_text(font, size, text, 0.0, 0.0, descriptor.color);
    canvas.into_image(1.0)
}

#[derive(Clone, Copy)]
enum Fit {
    Centre,
    Left,
}

/// CSS `background-size: contain` of an image within `rect`.
fn contain(image: &DecodedImage, rect: Rect, fit: Fit) -> Rect {
    let scale = (rect.width / image.width as f32).min(rect.height / image.height as f32);
    let (width, height) = (image.width as f32 * scale, image.height as f32 * scale);
    let x = match fit {
        Fit::Centre => rect.x + (rect.width - width) / 2.0,
        Fit::Left => rect.x,
    };
    Rect {
        x,
        y: rect.y + (rect.height - height) / 2.0,
        width,
        height,
    }
}

/// A structured indicator: a flex column `width_pixels` wide
/// with a 1px border, `spacing_pixels` padding and gap, and items aligned by
/// `alignment`: the label, the icon at its natural size, full-width meters
/// and the status cues.
fn structured_label(
    font: &fontdue::Font,
    size: f32,
    indicator: &BillboardIndicator,
    descriptor: &BillboardDescriptor,
    icons: &HashMap<String, Arc<DecodedImage>>,
    raster: Raster,
) -> LabelImage {
    enum Item<'a> {
        Text(&'a str, Option<&'a DecodedImage>),
        Icon(&'a DecodedImage),
        Meter(&'a BillboardMeter),
    }
    let line = LINE_HEIGHT * size;
    let meter_height = METER_HEIGHT_EM * size + 2.0 * BORDER_PIXELS;
    let mut items: Vec<Item<'_>> = Vec::new();
    if let Some(label) = &indicator.label {
        items.push(Item::Text(&label.fallback_text, None));
    }
    if let Some(icon) = indicator
        .icon
        .as_ref()
        .and_then(|icon| icons.get(&icon.identity))
    {
        items.push(Item::Icon(icon));
    }
    items.extend(indicator.meters.iter().map(Item::Meter));
    for cue in &indicator.status_cues {
        let icon = cue
            .icon
            .as_ref()
            .and_then(|icon| icons.get(&icon.identity))
            .map(Arc::as_ref);
        items.push(Item::Text(&cue.label.fallback_text, icon));
    }
    let spacing = indicator.spacing_pixels;
    let inset = BORDER_PIXELS + spacing;
    let content_width = (indicator.width_pixels - 2.0 * inset).max(0.0);
    let heights: Vec<f32> = items
        .iter()
        .map(|item| match item {
            Item::Text(..) => line,
            Item::Icon(icon) => icon.height as f32,
            Item::Meter(_) => meter_height,
        })
        .collect();
    let gaps = spacing * items.len().saturating_sub(1) as f32;
    let height = 2.0 * inset + heights.iter().sum::<f32>() + gaps;
    let mut canvas = Canvas::new(indicator.width_pixels, height, raster);
    let bounds = Rect {
        x: 0.0,
        y: 0.0,
        width: indicator.width_pixels,
        height,
    };
    let radius = indicator.style.radius_pixels;
    canvas.fill_rounded(bounds, radius, indicator.style.backing);
    canvas.stroke_rounded(bounds, radius, indicator.style.border);
    let align = |width: f32| match indicator.alignment {
        BillboardAlignment::Start => inset,
        BillboardAlignment::Center => inset + (content_width - width) / 2.0,
        BillboardAlignment::End => inset + content_width - width,
    };
    let mut top = inset;
    for (item, item_height) in items.iter().zip(&heights) {
        match item {
            Item::Text(text, icon) => {
                let width = text_width(font, size, text);
                let left = align(width);
                if let Some(icon) = icon {
                    let rect = Rect {
                        x: left,
                        y: top,
                        width,
                        height: line,
                    };
                    canvas.draw_image(icon, contain(icon, rect, Fit::Left));
                }
                canvas.draw_text(font, size, text, left, top, descriptor.color);
            }
            Item::Icon(icon) => {
                let rect = Rect {
                    x: align(icon.width as f32),
                    y: top,
                    width: icon.width as f32,
                    height: icon.height as f32,
                };
                canvas.draw_image(icon, rect);
            }
            Item::Meter(meter) => {
                // `width: 100%` plus a content-box border: the meter overflows
                // the content box by its border on each side.
                let rect = Rect {
                    x: inset - BORDER_PIXELS,
                    y: top,
                    width: content_width + 2.0 * BORDER_PIXELS,
                    height: meter_height,
                };
                draw_meter(&mut canvas, meter, rect);
            }
        }
        top += item_height + spacing;
    }
    canvas.into_image(indicator.style.opacity)
}

fn draw_meter(canvas: &mut Canvas, meter: &BillboardMeter, rect: Rect) {
    // CSS paints the background under the border as well.
    canvas.fill_rounded(rect, 0.0, meter.back);
    canvas.stroke_rounded(rect, 0.0, meter.border);
    let inner = rect.inset(BORDER_PIXELS);
    // A value outside the meter's range, or a range out of order or not
    // finite, fills it to an end (`max` takes NaN to 0, an empty fill): an
    // unclamped fill would be a rectangle of any size, filled pixel by pixel.
    let fraction = |value: f32| {
        ((value - meter.min) / (meter.max - meter.min))
            .max(0.0)
            .clamp(0.0, 1.0)
    };
    let filled = |fraction: f32| match meter.fill_direction {
        BillboardMeterFillDirection::LeftToRight => Rect {
            width: inner.width * fraction,
            ..inner
        },
        BillboardMeterFillDirection::RightToLeft => Rect {
            x: inner.x + inner.width * (1.0 - fraction),
            width: inner.width * fraction,
            ..inner
        },
        BillboardMeterFillDirection::BottomToTop => Rect {
            y: inner.y + inner.height * (1.0 - fraction),
            height: inner.height * fraction,
            ..inner
        },
        BillboardMeterFillDirection::TopToBottom => Rect {
            height: inner.height * fraction,
            ..inner
        },
    };
    canvas.fill_rounded(
        filled(fraction(meter.preview.unwrap_or(meter.current))),
        0.0,
        meter.preview_fill,
    );
    canvas.fill_rounded(filled(fraction(meter.current)), 0.0, meter.fill);
    if meter.segments > 1 {
        let vertical = matches!(
            meter.fill_direction,
            BillboardMeterFillDirection::BottomToTop | BillboardMeterFillDirection::TopToBottom
        );
        for segment in 1..=u32::from(meter.segments) {
            let at = segment as f32 / f32::from(meter.segments);
            let divider = if vertical {
                Rect {
                    y: inner.y + inner.height * at - 1.0,
                    height: 1.0,
                    ..inner
                }
            } else {
                Rect {
                    x: inner.x + inner.width * at - 1.0,
                    width: 1.0,
                    ..inner
                }
            };
            canvas.fill_rounded(divider, 0.0, SEGMENT_DIVIDER);
        }
    }
}

// ── Layout per view ────────────────────────────────────────────────────────

/// One label to draw in a view pass, in target pixels.
pub(crate) struct Placed {
    pub handle: BillboardHandle,
    /// Left, top, width, height.
    pub rect: [f32; 4],
    /// The anchor in target pixels and its depth (0..1).
    pub anchor: [f32; 3],
    /// Whether the anchor is in the view, where the scene's depth can hide it.
    pub anchor_in_view: bool,
    /// Metres from the eye to the anchor.
    pub distance: f32,
    pub layer: BillboardLayer,
    /// Sort depth for painter's order among depth-layer labels.
    pub depth: f32,
}

struct Projection {
    x: f32,
    y: f32,
    depth: f32,
    distance: f32,
    inside: bool,
}

/// Where the view sees an anchor, projected on the CPU (the perspective divide
/// applies even behind the camera, so a clamped label follows the mirrored
/// point).
fn project(view_proj: &glam::Mat4, eye: Vec3, point: Vec3, area: [f32; 4]) -> Projection {
    let clip = *view_proj * Vec4::new(point.x, point.y, point.z, 1.0);
    let ndc = clip.truncate() / clip.w;
    Projection {
        x: area[0] + (ndc.x + 1.0) / 2.0 * area[2],
        y: area[1] + (1.0 - ndc.y) / 2.0 * area[3],
        // Behind the camera no scene depth compares: the nearest.
        depth: if clip.w > 0.0 { ndc.z } else { depth::NEAR },
        distance: point.distance(eye),
        inside: clip.w > 0.0
            && (-1.0..=1.0).contains(&ndc.x)
            && (-1.0..=1.0).contains(&ndc.y)
            && (0.0..=1.0).contains(&ndc.z),
    }
}

impl Labels {
    /// The labels one view draws, visibility and layout applied. `area` is the view's viewport in target
    /// pixels: x, y, width, height.
    pub fn place(&mut self, view_proj: &glam::Mat4, eye: Vec3, area: [f32; 4]) -> Vec<Placed> {
        let mut placed = Vec::new();
        let mut structured: Vec<(BillboardHandle, Projection, BillboardLayoutPolicy)> = Vec::new();
        for (handle, label) in &self.active {
            let descriptor = &label.descriptor;
            let (Some(anchor), false) = (label.anchor, label.image.rgba.is_empty()) else {
                continue;
            };
            let projection = project(view_proj, eye, anchor, area);
            let is_structured = matches!(descriptor.content, BillboardContent::Structured { .. });
            if !descriptor.visible
                || (!is_structured && !projection.inside)
                || projection.distance > descriptor.max_distance
            {
                continue;
            }
            if is_structured {
                if let Some(layout) = &descriptor.layout {
                    structured.push((*handle, projection, layout.clone()));
                }
                continue;
            }
            let (width, height) = (label.image.width as f32, label.image.height as f32);
            placed.push(Placed {
                handle: *handle,
                rect: [
                    projection.x - width / 2.0,
                    projection.y - height,
                    width,
                    height,
                ],
                anchor: [projection.x, projection.y, projection.depth],
                anchor_in_view: projection.inside,
                distance: projection.distance,
                layer: descriptor.layer,
                depth: projection.depth,
            });
        }
        // Structured labels: priority first, then handle.
        structured.sort_by(|a, b| b.2.priority.cmp(&a.2.priority).then(a.0.cmp(&b.0)));
        let mut occupied: Vec<[f32; 4]> = Vec::new();
        for (handle, projection, policy) in structured {
            if occupied.len() >= MAX_VISIBLE_STRUCTURED {
                break;
            }
            let Some(label) = self.active.get_mut(&handle) else {
                continue;
            };
            let BillboardContent::Structured { indicator } = &label.descriptor.content else {
                continue;
            };
            let scale = layout_scale(&policy, projection.distance);
            // The image is already in target pixels; the policy's lengths are
            // CSS pixels.
            let css = self.pixel_ratio;
            let unscaled = label.image.height as f32;
            let width = label.image.width as f32 * scale;
            let height = unscaled * scale;
            // Placement uses the row estimate, not the rasterized height.
            let layout_height =
                estimated_height(indicator, label.descriptor.height_pixels) * scale * css;
            let half_width = indicator.width_pixels * scale * css / 2.0;
            // A negative safe area insets nothing: one reaching past the
            // view would let a stack step down it for ever.
            let safe = policy.safe_area;
            let (left, top, right, bottom) = (
                area[0] + safe.left_pixels.max(0.0) * css,
                area[1] + safe.top_pixels.max(0.0) * css,
                area[0] + area[2] - safe.right_pixels.max(0.0) * css,
                area[1] + area[3] - safe.bottom_pixels.max(0.0) * css,
            );
            let (mut x, mut y) = (projection.x, projection.y);
            let outside = x + half_width < left
                || x - half_width > right
                || y < top
                || y - layout_height > bottom;
            match policy.edge_behavior {
                BillboardEdgeBehavior::Cull if !projection.inside || outside => continue,
                BillboardEdgeBehavior::Cull => {}
                BillboardEdgeBehavior::Clamp => {
                    x = clamp(x, left + half_width, right - half_width);
                    y = clamp(y, top + layout_height, bottom);
                }
            }
            if let Some((px, py, pscale)) = label.placement {
                if (px - x).abs() < PLACEMENT_HYSTERESIS_PIXELS * css
                    && (py - y).abs() < PLACEMENT_HYSTERESIS_PIXELS * css
                    && (pscale - scale).abs() < SCALE_HYSTERESIS
                {
                    (x, y) = (px, py);
                }
            }
            let footprint = |x: f32, y: f32| [x - half_width, y - layout_height, x + half_width, y];
            let mut rect = footprint(x, y);
            match policy.overlap_behavior {
                BillboardOverlapBehavior::Stack => {
                    let step = (indicator.spacing_pixels * css + layout_height)
                        .max(STACK_MIN_STEP_PIXELS * css);
                    while occupied.iter().any(|other| overlaps(other, &rect))
                        && y - step - layout_height >= top
                    {
                        y -= step;
                        rect = footprint(x, y);
                    }
                }
                BillboardOverlapBehavior::Suppress => {
                    if occupied.iter().any(|other| overlaps(other, &rect)) {
                        continue;
                    }
                }
            }
            occupied.push(rect);
            label.placement = Some((x, y, scale));
            placed.push(Placed {
                handle,
                // The unscaled box is centred on x with its bottom at y; the
                // label scales about that box's centre.
                rect: [
                    x - width / 2.0,
                    y - (unscaled + height) / 2.0,
                    width,
                    height,
                ],
                anchor: [projection.x, projection.y, projection.depth],
                anchor_in_view: projection.inside,
                distance: projection.distance,
                layer: label.descriptor.layer,
                depth: projection.depth,
            });
        }
        // Painter's order: farther first, then creation order.
        placed.sort_by(|a, b| depth::farther_first(a.depth, b.depth).then(a.handle.cmp(&b.handle)));
        placed
    }
}

fn layout_scale(policy: &BillboardLayoutPolicy, distance: f32) -> f32 {
    match policy.sizing {
        BillboardLayoutSizing::ConstantPixels => 1.0,
        BillboardLayoutSizing::DistanceScaled {
            reference_distance,
            min_scale,
            max_scale,
        } => clamp(
            reference_distance / distance.max(f32::EPSILON),
            min_scale,
            max_scale,
        ),
    }
}

/// A structured indicator's estimated height: rows × height plus spacing
/// around them.
fn estimated_height(indicator: &BillboardIndicator, height_pixels: f32) -> f32 {
    let rows = usize::from(indicator.label.is_some())
        + indicator.meters.len()
        + usize::from(!indicator.status_cues.is_empty());
    let rows = rows as f32;
    height_pixels.max(rows * height_pixels + (rows + 1.0) * indicator.spacing_pixels)
}

/// Clamp, where a range narrower than zero, or one with a NaN end (from
/// lengths that overflow), centres rather than panics.
fn clamp(value: f32, minimum: f32, maximum: f32) -> f32 {
    if minimum <= maximum {
        value.clamp(minimum, maximum)
    } else {
        (minimum + maximum) / 2.0
    }
}

fn overlaps(a: &[f32; 4], b: &[f32; 4]) -> bool {
    a[0] < b[2] && a[2] > b[0] && a[1] < b[3] && a[3] > b[1]
}

// ── Drawing ─────────────────────────────────────────────────────────────────

/// Which labels a pass draws: the depth layers after the world, or
/// `AlwaysOnTop` after the viewmodel.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum LabelPass {
    Depth,
    OnTop,
}

/// Floats per instance: the NDC rect, the anchor, the view's area, and how
/// the fog takes it.
const INSTANCE_FLOATS: usize = 16;

struct LabelGpu {
    image_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    /// Per sample count of the scene depth: its layout, pipeline layout and
    /// shader.
    depth_variants: HashMap<u32, DepthVariant>,
    /// Per target and depth-tested (`true`) or not.
    pipelines: HashMap<(ColorTarget, bool), wgpu::RenderPipeline>,
    instances: wgpu::Buffer,
}

struct DepthVariant {
    depth_layout: wgpu::BindGroupLayout,
    pipeline_layout: wgpu::PipelineLayout,
    shader: wgpu::ShaderModule,
}

impl LabelGpu {
    fn new(device: &wgpu::Device) -> Self {
        let visible = wgpu::ShaderStages::FRAGMENT;
        Self {
            image_layout: device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("render-wgpu label image"),
                entries: &[
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: visible,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: true },
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 1,
                        visibility: visible,
                        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                        count: None,
                    },
                ],
            }),
            sampler: device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("render-wgpu label"),
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                ..Default::default()
            }),
            depth_variants: HashMap::new(),
            pipelines: HashMap::new(),
            instances: instance_buffer(device, 64),
        }
    }

    fn variant(
        &mut self,
        device: &wgpu::Device,
        layouts: &mut Layouts,
        samples: u32,
    ) -> &DepthVariant {
        let multisampled = samples > 1;
        let image_layout = &self.image_layout;
        self.depth_variants.entry(samples).or_insert_with(|| {
            let depth_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("render-wgpu label scene"),
                entries: &[
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Depth,
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled,
                        },
                        count: None,
                    },
                    // Auto exposure's adapted value.
                    wgpu::BindGroupLayoutEntry {
                        binding: 1,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: false },
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: None,
                    },
                ],
            });
            DepthVariant {
                pipeline_layout: device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                    label: Some("render-wgpu label"),
                    bind_group_layouts: &[
                        Some(&layouts.frame),
                        Some(image_layout),
                        Some(&depth_layout),
                    ],
                    immediate_size: 0,
                }),
                shader: standard(layouts.shaders.module(
                    device,
                    Entry::Labels,
                    Features::default().with(Features::ONE_SAMPLE, !multisampled),
                )),
                depth_layout,
            }
        })
    }

    fn pipeline(
        &mut self,
        device: &wgpu::Device,
        layouts: &mut Layouts,
        target: ColorTarget,
        depth_tested: bool,
    ) -> &wgpu::RenderPipeline {
        if !self.pipelines.contains_key(&(target, depth_tested)) {
            let variant = self.variant(device, layouts, target.samples);
            let blend = wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                operation: wgpu::BlendOperation::Add,
            };
            let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("render-wgpu label"),
                layout: Some(&variant.pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &variant.shader,
                    entry_point: Some("vs_label"),
                    compilation_options: Default::default(),
                    buffers: &[Some(wgpu::VertexBufferLayout {
                        array_stride: (INSTANCE_FLOATS * 4) as u64,
                        step_mode: wgpu::VertexStepMode::Instance,
                        attributes: &wgpu::vertex_attr_array![
                            0 => Float32x4, 1 => Float32x4, 2 => Float32x4, 3 => Float32x4
                        ],
                    })],
                },
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleStrip,
                    ..Default::default()
                },
                // Labels test the scene's depth in the shader: the image
                // they draw into is single-sample.
                depth_stencil: None,
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &variant.shader,
                    entry_point: Some(match (depth_tested, target.motion) {
                        (true, false) => "fs_label_tested",
                        (false, false) => "fs_label",
                        (true, true) => "fs_label_tested_reactive",
                        (false, true) => "fs_label_reactive",
                    }),
                    compilation_options: Default::default(),
                    // Beside a motion target, the reactive mask
                    // (`motion.rs`).
                    targets: &target.targets(
                        wgpu::ColorTargetState {
                            format: target.format,
                            blend: Some(wgpu::BlendState {
                                color: blend,
                                alpha: blend,
                            }),
                            write_mask: wgpu::ColorWrites::ALL,
                        },
                        crate::motion::MotionWrite::Reactive,
                    ),
                }),
                multiview_mask: None,
                cache: None,
            });
            self.pipelines.insert((target, depth_tested), pipeline);
        }
        &self.pipelines[&(target, depth_tested)]
    }

    fn upload(&self, gpu: &crate::Gpu, image: &LabelImage) -> wgpu::BindGroup {
        use wgpu::util::DeviceExt;
        let texture = gpu.device.create_texture_with_data(
            &gpu.queue,
            &wgpu::TextureDescriptor {
                label: Some("render-wgpu label"),
                size: crate::target::extent(image.width, image.height),
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8UnormSrgb,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            },
            wgpu::util::TextureDataOrder::LayerMajor,
            &image.rgba,
        );
        let view = texture.create_view(&Default::default());
        gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("render-wgpu label"),
            layout: &self.image_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        })
    }
}

fn instance_buffer(device: &wgpu::Device, labels: usize) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("render-wgpu label instances"),
        size: (labels * INSTANCE_FLOATS * 4) as u64,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

impl Renderer {
    /// Lay out the labels one primary view draws.
    pub(crate) fn place_labels(&mut self, camera: &CameraMatrices, area: PixelRect) -> Vec<Placed> {
        if self.labels.active.is_empty() {
            return Vec::new();
        }
        let area = [
            area.x as f32,
            area.y as f32,
            area.width as f32,
            area.height as f32,
        ];
        self.labels.place(&camera.view_proj, camera.eye, area)
    }

    /// Draw one pass's labels over the target, within the view's area,
    /// marking the reactive mask in `motion` beside it: the primary frame's
    /// motion target while a temporal stage reads the picture the labels
    /// draw into (`Temporal::single_sample_target`), and None for any other
    /// draw. Returns the draws.
    pub(crate) fn draw_labels(
        &mut self,
        target: &TargetView<'_>,
        area: PixelRect,
        placed: &[Placed],
        pass: LabelPass,
        motion: Option<&wgpu::TextureView>,
    ) -> u32 {
        let drawn: Vec<&Placed> = placed
            .iter()
            .filter(|label| {
                (label.layer == BillboardLayer::AlwaysOnTop) == (pass == LabelPass::OnTop)
            })
            .collect();
        if drawn.is_empty() {
            return 0;
        }
        let Labels { active, gpu, .. } = &mut self.labels;
        let device = &self.gpu.device;
        let gpu_labels = gpu.get_or_insert_with(|| LabelGpu::new(device));
        let (width, height) = (target.width as f32, target.height as f32);
        let adapts = self.tables.environment.auto_exposure.is_some();
        let ceiling = crate::finish::ceiling(target.format);
        let mut rows: Vec<f32> = Vec::with_capacity(drawn.len() * INSTANCE_FLOATS);
        for label in &drawn {
            if let Some(active) = active.get_mut(&label.handle) {
                if active.texture.is_none() {
                    active.texture = Some(gpu_labels.upload(&self.gpu, &active.image));
                }
            }
            // Whole pixels, so an unscaled label maps texels to pixels.
            let [left, top, label_width, label_height] = label.rect;
            let (left, top) = (left.round(), top.round());
            rows.extend_from_slice(&[
                left / width * 2.0 - 1.0,
                1.0 - top / height * 2.0,
                (left + label_width) / width * 2.0 - 1.0,
                1.0 - (top + label_height) / height * 2.0,
                label.anchor[0],
                label.anchor[1],
                label.anchor[2],
                f32::from(u8::from(
                    label.layer == BillboardLayer::Occluded && label.anchor_in_view,
                )),
                area.x as f32,
                area.y as f32,
                area.width as f32,
                area.height as f32,
                if pass == LabelPass::Depth && label.anchor_in_view {
                    label.distance
                } else {
                    0.0
                },
                f32::from(u8::from(adapts)),
                ceiling,
                0.0,
            ]);
        }
        let bytes: &[u8] = bytemuck::cast_slice(&rows);
        if gpu_labels.instances.size() < bytes.len() as u64 {
            gpu_labels.instances = instance_buffer(device, drawn.len().next_power_of_two());
        }
        self.gpu.queue.write_buffer(&gpu_labels.instances, 0, bytes);
        // The image's format and the scene depth's samples, and whether the
        // labels mark a motion target's reactive mask (`motion.rs`).
        let key = ColorTarget {
            motion: motion.is_some(),
            ..ColorTarget::new(target.format, target.samples)
        };
        gpu_labels.pipeline(device, &mut self.layouts, key, true);
        gpu_labels.pipeline(device, &mut self.layouts, key, false);
        let variant = gpu_labels.variant(device, &mut self.layouts, key.samples);
        let depth_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("render-wgpu label scene"),
            layout: &variant.depth_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(target.depth),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(self.finish.post.exposure()),
                },
            ],
        });
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("render-wgpu labels"),
        });
        let mut draws = 0;
        {
            let kept = |view| {
                Some(wgpu::RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })
            };
            let attachments = [kept(target.color), motion.and_then(kept)];
            let mut render = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("render-wgpu labels"),
                color_attachments: &attachments[..1 + usize::from(motion.is_some())],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            render.set_scissor_rect(area.x, area.y, area.width, area.height);
            render.set_vertex_buffer(0, gpu_labels.instances.slice(..));
            render.set_bind_group(0, &self.frame_bind_group, &[]);
            render.set_bind_group(2, &depth_group, &[]);
            let mut bound = None;
            for (index, label) in drawn.iter().enumerate() {
                let Some(texture) = active
                    .get(&label.handle)
                    .and_then(|active| active.texture.as_ref())
                else {
                    continue;
                };
                let depth_tested = label.layer == BillboardLayer::DepthTested;
                if bound != Some(depth_tested) {
                    render.set_pipeline(&gpu_labels.pipelines[&(key, depth_tested)]);
                    bound = Some(depth_tested);
                }
                render.set_bind_group(1, texture, &[]);
                let instance = index as u32;
                render.draw(0..4, instance..instance + 1);
                draws += 1;
            }
        }
        self.gpu.queue.submit([encoder.finish()]);
        draws
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use render_presentation::BillboardLocalizedText;

    const UNSCALED: Raster = Raster {
        scale: 1.0,
        max_extent: 8192,
    };

    #[test]
    fn a_label_wider_than_the_device_limit_draws_what_fits() {
        let limit = Raster {
            scale: 2.0,
            max_extent: 64,
        };
        let mut canvas = Canvas::new(1.0e30, 10.0, limit);
        assert_eq!((canvas.width, canvas.height), (64, 20));
        // Fills walk the canvas, not 1e30 pixels (that one returns at all),
        // and a rect past the limit covers all of it.
        let wide = |width: f32| Rect {
            x: 0.0,
            y: 0.0,
            width,
            height: 10.0,
        };
        canvas.fill_rounded(wide(1.0e30), 0.0, [1.0; 4]);
        canvas.stroke_rounded(wide(1.0e30), 0.0, [1.0; 4]);
        canvas.fill_rounded(wide(1000.0), 0.0, [1.0; 4]);
        assert!(canvas.pixels.iter().all(|pixel| pixel[3] == 1.0));
        let image = canvas.into_image(1.0);
        assert_eq!(image.rgba.len(), 64 * 20 * 4);
    }

    #[test]
    fn a_label_past_the_budget_draws_what_fits_on_a_device_that_takes_more() {
        // A 32768 px device limit let a 20000 px indicator size a canvas of
        // 20000 x 20000 f32 pixels (6.4 GB) before anything was drawn.
        let large = Raster {
            scale: 1.0,
            max_extent: 32768,
        };
        let canvas = Canvas::new(20_000.0, 20_000.0, large);
        assert_eq!(
            (canvas.width, canvas.height),
            (MAX_LABEL_SIDE_PIXELS, MAX_LABEL_SIDE_PIXELS)
        );
        let small = Raster {
            scale: 1.0,
            max_extent: 2048,
        };
        assert_eq!(Canvas::new(20_000.0, 10.0, small).width, 2048);
        assert_eq!(Canvas::new(300.0, 10.0, large).width, 300);
    }

    #[test]
    fn template_values_are_not_searched_for_placeholders() {
        let argument = |name: &str, value: &str| BillboardTemplateArgument {
            name: name.to_owned(),
            value: value.to_owned(),
        };
        // Each value names the next twice: replacing argument by argument
        // doubled the text per argument (2^24 copies here).
        let arguments: Vec<_> = (0..24)
            .map(|index| {
                argument(
                    &format!("a{index}"),
                    &format!("{{a{0}}}{{a{0}}}", index + 1),
                )
            })
            .collect();
        let filled = fill_template("<{a0}>", &arguments);
        assert!(filled.len() < 64, "{} bytes", filled.len());
        assert_eq!(filled, "<{a1}{a1}>");
        let name = [argument("name", "A-7")];
        assert_eq!(
            fill_template("Crate {name} {{name}} {missing} {", &name),
            "Crate A-7 {A-7} {missing} {"
        );
        // Opening braces with no closing one are kept as they are.
        assert_eq!(fill_template("{a {b {c", &name), "{a {b {c");
    }

    #[test]
    fn a_layout_clamp_with_a_nan_or_reversed_range_centres() {
        assert_eq!(clamp(5.0, 0.0, 2.0), 2.0);
        assert_eq!(clamp(5.0, 4.0, 2.0), 3.0);
        assert!(clamp(5.0, f32::NAN, 2.0).is_nan());
        assert!(clamp(5.0, 0.0, f32::NAN).is_nan());
    }

    #[test]
    fn a_meter_value_outside_its_range_fills_it_to_an_end() {
        let meter = |current: f32, min: f32, max: f32| BillboardMeter {
            id: "health".to_owned(),
            accessible_label: BillboardLocalizedText {
                localization_key: String::new(),
                fallback_text: String::new(),
            },
            current,
            min,
            max,
            preview: None,
            fill_direction: BillboardMeterFillDirection::LeftToRight,
            segments: 0,
            fill: [1.0; 4],
            preview_fill: [0.0; 4],
            back: [0.0; 4],
            border: [0.0; 4],
        };
        let rect = Rect {
            x: 0.0,
            y: 0.0,
            width: 10.0,
            height: 4.0,
        };
        let filled = |meter: &BillboardMeter| {
            let mut canvas = Canvas::new(10.0, 4.0, UNSCALED);
            draw_meter(&mut canvas, meter, rect);
            canvas.pixels.iter().filter(|pixel| pixel[3] > 0.0).count()
        };
        let full = filled(&meter(1.0, 0.0, 1.0));
        assert_eq!(full, 8 * 2, "the inner rect, inside its 1px border");
        // Far past the end, or with the range reversed or NaN, the fill stays
        // within the meter rather than spanning a rectangle of any size.
        assert_eq!(filled(&meter(1.0e30, 0.0, 1.0)), full);
        assert_eq!(filled(&meter(-1.0e30, 0.0, 1.0)), 0);
        assert_eq!(filled(&meter(2.0, 1.0, 0.0)), 0);
        assert_eq!(filled(&meter(f32::NAN, 0.0, 1.0)), 0);
        assert_eq!(filled(&meter(0.5, 0.0, 0.0)), full);
    }
}
