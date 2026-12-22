use std::collections::{BTreeMap, BTreeSet};

use render_model::RenderAssetKind;
use serde::{Deserialize, Serialize};

use crate::{
    verify_asset, PresentationAssetError, PresentationAssetLookup, PresentationOp,
    PresentationOpMeta,
};

const MAX_BILLBOARD_DIAGNOSTICS: usize = 128;
pub(crate) const MIN_POSITIVE_BILLBOARD_VALUE: f32 = f32::EPSILON;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct BillboardHandle(u64);

impl BillboardHandle {
    pub const fn new(raw: u64) -> Self {
        Self(raw)
    }

    pub const fn raw(self) -> u64 {
        self.0
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum BillboardAnchor {
    World { position: [f32; 3] },
    EntityAttached { entity: u64, offset: [f32; 3] },
}

impl BillboardAnchor {
    /// The entity the anchor follows, if it follows one.
    pub fn entity(&self) -> Option<u64> {
        match self {
            Self::World { .. } => None,
            Self::EntityAttached { entity, .. } => Some(*entity),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BillboardTemplateArgument {
    pub name: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BillboardTextureRef {
    pub asset: String,
    pub identity: String,
}

/// A host-neutral localized string. Hosts choose the active locale and retain
/// the fallback for deterministic display and accessibility behavior.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BillboardLocalizedText {
    pub localization_key: String,
    pub fallback_text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BillboardMeterFillDirection {
    LeftToRight,
    RightToLeft,
    BottomToTop,
    TopToBottom,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BillboardMeter {
    /// Stable authored identity used by hosts when updating a meter in place.
    pub id: String,
    pub accessible_label: BillboardLocalizedText,
    pub current: f32,
    pub min: f32,
    pub max: f32,
    pub preview: Option<f32>,
    pub fill_direction: BillboardMeterFillDirection,
    pub segments: u8,
    pub fill: [f32; 4],
    pub preview_fill: [f32; 4],
    pub back: [f32; 4],
    pub border: [f32; 4],
}

impl BillboardMeter {
    /// Derive a normalized current fraction without storing a second
    /// presentation authority in the descriptor.
    pub fn current_fraction(&self) -> Option<f32> {
        normalized_fraction(self.current, self.min, self.max)
    }

    /// Derive a normalized preview fraction without storing a second
    /// presentation authority in the descriptor.
    pub fn preview_fraction(&self) -> Option<f32> {
        self.preview
            .and_then(|value| normalized_fraction(value, self.min, self.max))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BillboardStatusCue {
    /// Stable authored identity used by hosts when updating a cue in place.
    pub id: String,
    pub label: BillboardLocalizedText,
    pub icon: Option<BillboardTextureRef>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BillboardStyle {
    pub opacity: f32,
    pub backing: [f32; 4],
    pub border: [f32; 4],
    pub radius_pixels: f32,
}

impl Default for BillboardStyle {
    fn default() -> Self {
        Self {
            opacity: 1.0,
            backing: [0.0; 4],
            border: [0.0; 4],
            radius_pixels: 0.0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BillboardAlignment {
    Start,
    Center,
    End,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum BillboardLayoutSizing {
    ConstantPixels,
    DistanceScaled {
        reference_distance: f32,
        min_scale: f32,
        max_scale: f32,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BillboardSafeArea {
    pub top_pixels: f32,
    pub right_pixels: f32,
    pub bottom_pixels: f32,
    pub left_pixels: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BillboardEdgeBehavior {
    Clamp,
    Cull,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BillboardOverlapBehavior {
    Stack,
    Suppress,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BillboardLayoutPolicy {
    pub priority: i32,
    pub sizing: BillboardLayoutSizing,
    pub safe_area: BillboardSafeArea,
    pub edge_behavior: BillboardEdgeBehavior,
    pub overlap_behavior: BillboardOverlapBehavior,
}

/// A bounded, renderer-neutral world indicator. It deliberately has no input
/// or pointer-routing fields: ordinary indicators are noninteractive and
/// pointer-transparent in every host.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BillboardIndicator {
    pub label: Option<BillboardLocalizedText>,
    pub icon: Option<BillboardTextureRef>,
    pub accessible_label: BillboardLocalizedText,
    pub meters: Vec<BillboardMeter>,
    pub status_cues: Vec<BillboardStatusCue>,
    pub width_pixels: f32,
    pub spacing_pixels: f32,
    pub alignment: BillboardAlignment,
    pub style: BillboardStyle,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum BillboardContent {
    Text {
        localization_key: String,
        fallback_text: String,
        arguments: Vec<BillboardTemplateArgument>,
    },
    Value {
        label_key: String,
        fallback_label: String,
        value: String,
        unit_key: Option<String>,
        fallback_unit: Option<String>,
    },
    Icon {
        texture: BillboardTextureRef,
        alt_key: String,
        fallback_alt: String,
    },
    Structured {
        indicator: BillboardIndicator,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum BillboardFontRef {
    System {
        family: String,
    },
    Asset {
        asset: String,
        identity: String,
        family: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BillboardLayer {
    AlwaysOnTop,
    DepthTested,
    Occluded,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BillboardDescriptor {
    pub anchor: BillboardAnchor,
    pub content: BillboardContent,
    pub font: BillboardFontRef,
    pub height_pixels: f32,
    pub color: [f32; 4],
    pub background: [f32; 4],
    pub max_distance: f32,
    pub layer: BillboardLayer,
    pub visible: bool,
    /// Legacy billboard content omits layout. Structured content must carry
    /// one so hosts have an explicit bounded screen-layout policy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layout: Option<BillboardLayoutPolicy>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BillboardPatch {
    pub anchor: Option<BillboardAnchor>,
    pub content: Option<BillboardContent>,
    pub font: Option<BillboardFontRef>,
    pub height_pixels: Option<f32>,
    pub color: Option<[f32; 4]>,
    pub background: Option<[f32; 4]>,
    pub max_distance: Option<f32>,
    pub layer: Option<BillboardLayer>,
    pub visible: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layout: Option<BillboardLayoutPolicy>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "op",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum BillboardProjectionOp {
    Create {
        handle: BillboardHandle,
        descriptor: BillboardDescriptor,
    },
    Update {
        handle: BillboardHandle,
        patch: BillboardPatch,
    },
    Destroy {
        handle: BillboardHandle,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BillboardProjectionDiagnosticCode {
    InvalidDescriptor,
    AssetMissing,
    AssetKindMismatch,
    UnknownHandle,
    AnchorMissing,
    UnavailableHost,
    FontLoadFailed,
    IconLoadFailed,
    HostFailure,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BillboardProjectionDiagnostic {
    pub code: BillboardProjectionDiagnosticCode,
    pub sequence: u32,
    pub handle: Option<BillboardHandle>,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BillboardProjectionReadout {
    pub active_billboards: u32,
    pub referenced_fonts: u32,
    pub referenced_icons: u32,
    pub diagnostics: Vec<BillboardProjectionDiagnostic>,
}

#[derive(Debug, Clone, Default)]
pub struct BillboardProjector {
    active: BTreeMap<BillboardHandle, BillboardDescriptor>,
    referenced_fonts: BTreeSet<String>,
    referenced_icons: BTreeSet<String>,
    diagnostics: Vec<BillboardProjectionDiagnostic>,
}

impl BillboardProjector {
    /// Apply one operation to the retained billboards, with what its
    /// descriptor asks for outside its range, drawn as given, for the caller
    /// to warn of. Each operation validates before it mutates, so a refusal
    /// leaves every entry as it was.
    pub fn project(
        &mut self,
        assets: &impl PresentationAssetLookup,
        meta: PresentationOpMeta,
        op: BillboardProjectionOp,
    ) -> Result<(PresentationOp, Option<&'static str>), BillboardProjectionDiagnostic> {
        match self.validate_and_apply(assets, &op) {
            Ok(perceived) => Ok((PresentationOp::Billboard { meta, op }, perceived)),
            Err(code) => {
                let diagnostic = BillboardProjectionDiagnostic {
                    code,
                    sequence: meta.sequence,
                    handle: operation_handle(&op),
                    message: diagnostic_message(code).to_string(),
                };
                self.retain_diagnostic(diagnostic.clone());
                Err(diagnostic)
            }
        }
    }

    pub fn descriptor(&self, handle: BillboardHandle) -> Option<&BillboardDescriptor> {
        self.active.get(&handle)
    }

    /// The entities retained labels are attached to.
    pub fn followed_entities(&self) -> impl Iterator<Item = u64> + '_ {
        self.active
            .values()
            .filter_map(|descriptor| descriptor.anchor.entity())
    }

    /// Iterates retained billboards in stable handle order for a baseline.
    pub fn active_billboards(
        &self,
    ) -> impl Iterator<Item = (BillboardHandle, &BillboardDescriptor)> + '_ {
        self.active
            .iter()
            .map(|(&handle, descriptor)| (handle, descriptor))
    }

    pub fn readout(&self) -> BillboardProjectionReadout {
        BillboardProjectionReadout {
            active_billboards: self.active.len() as u32,
            referenced_fonts: self.referenced_fonts.len() as u32,
            referenced_icons: self.referenced_icons.len() as u32,
            diagnostics: self.diagnostics.clone(),
        }
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }

    fn retain_diagnostic(&mut self, diagnostic: BillboardProjectionDiagnostic) {
        if let Some(index) = self.diagnostics.iter().position(|existing| {
            existing.code == diagnostic.code
                && existing.handle == diagnostic.handle
                && existing.message == diagnostic.message
        }) {
            self.diagnostics[index] = diagnostic;
            return;
        }
        if self.diagnostics.len() == MAX_BILLBOARD_DIAGNOSTICS {
            self.diagnostics.remove(0);
        }
        self.diagnostics.push(diagnostic);
    }

    fn validate_and_apply(
        &mut self,
        assets: &impl PresentationAssetLookup,
        op: &BillboardProjectionOp,
    ) -> Result<Option<&'static str>, BillboardProjectionDiagnosticCode> {
        let perceived = match op {
            // Creating a live handle replaces its billboard.
            BillboardProjectionOp::Create { handle, descriptor } => {
                let perceived = validate_descriptor(assets, descriptor)?;
                self.record_assets(descriptor);
                self.active.insert(*handle, descriptor.clone());
                perceived
            }
            BillboardProjectionOp::Update { handle, patch } => {
                let current = self
                    .active
                    .get(handle)
                    .cloned()
                    .ok_or(BillboardProjectionDiagnosticCode::UnknownHandle)?;
                let updated = current.patched(patch);
                let perceived = validate_descriptor(assets, &updated)?;
                self.record_assets(&updated);
                self.active.insert(*handle, updated);
                perceived
            }
            BillboardProjectionOp::Destroy { handle } => {
                if self.active.remove(handle).is_none() {
                    return Err(BillboardProjectionDiagnosticCode::UnknownHandle);
                }
                None
            }
        };
        Ok(perceived)
    }

    fn record_assets(&mut self, descriptor: &BillboardDescriptor) {
        if let BillboardFontRef::Asset { asset, .. } = &descriptor.font {
            self.referenced_fonts.insert(asset.clone());
        }
        match &descriptor.content {
            BillboardContent::Icon { texture, .. } => {
                self.referenced_icons.insert(texture.asset.clone());
            }
            BillboardContent::Structured { indicator } => {
                if let Some(icon) = &indicator.icon {
                    self.referenced_icons.insert(icon.asset.clone());
                }
                for cue in &indicator.status_cues {
                    if let Some(icon) = &cue.icon {
                        self.referenced_icons.insert(icon.asset.clone());
                    }
                }
            }
            BillboardContent::Text { .. } | BillboardContent::Value { .. } => {}
        }
    }
}

/// A label canvas's longest side in pixels (smaller where the device's
/// largest texture is): its f32 canvas grows as the square of its side, so
/// a very wide indicator sized to the device's 32768 px was a 16 GiB
/// canvas and an allocation abort. A larger label draws what fits.
pub const MAX_LABEL_SIDE_PIXELS: u32 = 4096;

/// The tallest billboard text, in CSS pixels: the label's canvas is sized
/// from it, and a taller one passes the device's largest texture.
pub(crate) const MAX_BILLBOARD_HEIGHT_PIXELS: f32 = 256.0;

/// Checks a billboard. Refused: any value that is not finite, which reaches
/// the frame diffs a scene snapshot cannot read back (an infinite extent
/// also overflows the label's canvas); a height over
/// `MAX_BILLBOARD_HEIGHT_PIXELS`, which sizes the canvas past the device's
/// largest texture; and a distance scale bound that is not above 0 (a zero
/// scale times an overflowed height is NaN). A font or icon the assets
/// lack, or of another kind, is refused. Anything else it perceived is
/// named and drawn as given: a height not above 0, a maximum distance not
/// above 0 (it only hides the label), a structured indicator without a
/// layout (not placed), a narrow indicator or negative spacing, a negative
/// safe area (render-wgpu insets nothing for it), a scale reference not
/// above 0 or bounds out of order (the clamp centres), and a meter's values
/// out of order or range (its fill is clamped to the meter).
/// Colours and opacity are clamped when the label is drawn; keys, texts and
/// ids are only read, a duplicate is drawn twice, and an empty text draws
/// nothing; a layout on other content is not read.
pub(crate) fn validate_descriptor(
    assets: &impl PresentationAssetLookup,
    descriptor: &BillboardDescriptor,
) -> Result<Option<&'static str>, BillboardProjectionDiagnosticCode> {
    let anchor = match descriptor.anchor {
        BillboardAnchor::World { position } => position,
        BillboardAnchor::EntityAttached { offset, .. } => offset,
    };
    if !descriptor.height_pixels.is_finite()
        || descriptor.height_pixels > MAX_BILLBOARD_HEIGHT_PIXELS
        || ![descriptor.max_distance]
            .into_iter()
            .chain(anchor)
            .chain(descriptor.color)
            .chain(descriptor.background)
            .all(f32::is_finite)
    {
        return Err(BillboardProjectionDiagnosticCode::InvalidDescriptor);
    }
    let layout = match (&descriptor.content, &descriptor.layout) {
        (BillboardContent::Structured { .. }, Some(layout)) => validate_layout_policy(layout)?,
        (BillboardContent::Structured { .. }, None) => {
            Some("a structured indicator without a layout, which is not placed")
        }
        _ => None,
    };
    let content = validate_content(assets, &descriptor.content)?;
    validate_font(assets, &descriptor.font)?;
    let height = (descriptor.height_pixels < MIN_POSITIVE_BILLBOARD_VALUE)
        .then_some("a height not above 0 pixels");
    let distance = (!at_least(descriptor.max_distance, MIN_POSITIVE_BILLBOARD_VALUE))
        .then_some("a maximum distance that is not above 0");
    Ok(height.or(distance).or(layout).or(content))
}

pub(crate) fn validate_content(
    assets: &impl PresentationAssetLookup,
    content: &BillboardContent,
) -> Result<Option<&'static str>, BillboardProjectionDiagnosticCode> {
    match content {
        BillboardContent::Icon { texture, .. } => {
            validate_texture_ref(assets, texture)?;
            Ok(None)
        }
        BillboardContent::Structured { indicator } => validate_indicator(assets, indicator),
        BillboardContent::Text { .. } | BillboardContent::Value { .. } => Ok(None),
    }
}

fn validate_indicator(
    assets: &impl PresentationAssetLookup,
    indicator: &BillboardIndicator,
) -> Result<Option<&'static str>, BillboardProjectionDiagnosticCode> {
    let style = &indicator.style;
    if ![
        indicator.width_pixels,
        indicator.spacing_pixels,
        style.opacity,
        style.radius_pixels,
    ]
    .into_iter()
    .chain(style.backing)
    .chain(style.border)
    .all(f32::is_finite)
        || !indicator.meters.iter().all(|meter| {
            [meter.current, meter.min, meter.max]
                .into_iter()
                .chain(meter.preview)
                .chain(meter.fill)
                .chain(meter.preview_fill)
                .chain(meter.back)
                .chain(meter.border)
                .all(f32::is_finite)
        })
    {
        return Err(BillboardProjectionDiagnosticCode::InvalidDescriptor);
    }
    for icon in indicator.icon.iter().chain(
        indicator
            .status_cues
            .iter()
            .filter_map(|cue| cue.icon.as_ref()),
    ) {
        validate_texture_ref(assets, icon)?;
    }
    let extent = (indicator.width_pixels < 1.0 || indicator.spacing_pixels < 0.0)
        .then_some("an indicator narrower than 1 pixel or with negative spacing");
    // Twice the spacing insets the indicator, so either past the budget
    // draws only what fits on `MAX_LABEL_SIDE_PIXELS`.
    let budget = MAX_LABEL_SIDE_PIXELS as f32;
    let clipped = (indicator.width_pixels > budget || 2.0 * indicator.spacing_pixels > budget)
        .then_some("an indicator wider or spaced past the label budget, which draws what fits");
    let meters = indicator
        .meters
        .iter()
        .any(|meter| !meter_in_range(meter))
        .then_some("a meter whose values are not ordered and within its range");
    Ok(extent.or(clipped).or(meters))
}

/// A meter's values finite, its minimum below its maximum and its current
/// and preview values between them. The renderer clamps the fill to the
/// meter whatever they are.
fn meter_in_range(meter: &BillboardMeter) -> bool {
    meter.current_fraction().is_some()
        && meter
            .preview
            .is_none_or(|_| meter.preview_fraction().is_some())
}

fn validate_texture_ref(
    assets: &impl PresentationAssetLookup,
    texture: &BillboardTextureRef,
) -> Result<(), BillboardProjectionDiagnosticCode> {
    verify_asset(assets, &texture.asset, RenderAssetKind::Texture).map_err(asset_diagnostic)
}

pub(crate) fn validate_layout_policy(
    policy: &BillboardLayoutPolicy,
) -> Result<Option<&'static str>, BillboardProjectionDiagnosticCode> {
    let safe_area = [
        policy.safe_area.top_pixels,
        policy.safe_area.right_pixels,
        policy.safe_area.bottom_pixels,
        policy.safe_area.left_pixels,
    ];
    if !safe_area.iter().all(|value| value.is_finite()) {
        return Err(BillboardProjectionDiagnosticCode::InvalidDescriptor);
    }
    let mut perceived = safe_area
        .iter()
        .any(|value| *value < 0.0)
        .then_some("a negative safe area");
    match &policy.sizing {
        BillboardLayoutSizing::ConstantPixels => {}
        BillboardLayoutSizing::DistanceScaled {
            reference_distance,
            min_scale,
            max_scale,
        } => {
            if !reference_distance.is_finite()
                || !min_scale.is_finite()
                || !max_scale.is_finite()
                || *min_scale <= 0.0
                || *max_scale <= 0.0
            {
                return Err(BillboardProjectionDiagnosticCode::InvalidDescriptor);
            }
            if !at_least(*reference_distance, MIN_POSITIVE_BILLBOARD_VALUE)
                || !at_least(*min_scale, MIN_POSITIVE_BILLBOARD_VALUE)
                || !at_least(*max_scale, MIN_POSITIVE_BILLBOARD_VALUE)
                || min_scale > max_scale
            {
                perceived = perceived.or(Some(
                    "a distance scale whose reference or bounds are not above 0, or whose bounds are out of order",
                ));
            }
        }
    }
    Ok(perceived)
}

pub(crate) fn validate_font(
    assets: &impl PresentationAssetLookup,
    font: &BillboardFontRef,
) -> Result<(), BillboardProjectionDiagnosticCode> {
    match font {
        BillboardFontRef::System { .. } => Ok(()),
        BillboardFontRef::Asset { asset, .. } => {
            verify_asset(assets, asset, RenderAssetKind::Font).map_err(asset_diagnostic)
        }
    }
}

impl BillboardDescriptor {
    /// This descriptor with `patch` applied. Patching content to anything but
    /// a structured indicator drops the layout unless the patch carries one.
    pub fn patched(self, patch: &BillboardPatch) -> Self {
        let mut descriptor = self;
        if let Some(value) = &patch.anchor {
            descriptor.anchor = value.clone();
        }
        if let Some(value) = &patch.content {
            let structured = matches!(value, BillboardContent::Structured { .. });
            descriptor.content = value.clone();
            if !structured && patch.layout.is_none() {
                descriptor.layout = None;
            }
        }
        if let Some(value) = &patch.font {
            descriptor.font = value.clone();
        }
        if let Some(value) = patch.height_pixels {
            descriptor.height_pixels = value;
        }
        if let Some(value) = patch.color {
            descriptor.color = value;
        }
        if let Some(value) = patch.background {
            descriptor.background = value;
        }
        if let Some(value) = patch.max_distance {
            descriptor.max_distance = value;
        }
        if let Some(value) = patch.layer {
            descriptor.layer = value;
        }
        if let Some(value) = patch.visible {
            descriptor.visible = value;
        }
        if let Some(value) = &patch.layout {
            descriptor.layout = Some(value.clone());
        }
        descriptor
    }
}

fn at_least(value: f32, minimum: f32) -> bool {
    value.is_finite() && value >= minimum
}

fn normalized_fraction(value: f32, minimum: f32, maximum: f32) -> Option<f32> {
    let range = maximum - minimum;
    if value.is_finite()
        && minimum.is_finite()
        && maximum.is_finite()
        && range.is_finite()
        && range > 0.0
        && value >= minimum
        && value <= maximum
    {
        Some((value - minimum) / range)
    } else {
        None
    }
}

fn asset_diagnostic(error: PresentationAssetError) -> BillboardProjectionDiagnosticCode {
    match error {
        PresentationAssetError::Missing => BillboardProjectionDiagnosticCode::AssetMissing,
        PresentationAssetError::WrongKind => BillboardProjectionDiagnosticCode::AssetKindMismatch,
    }
}

fn operation_handle(op: &BillboardProjectionOp) -> Option<BillboardHandle> {
    Some(match op {
        BillboardProjectionOp::Create { handle, .. }
        | BillboardProjectionOp::Update { handle, .. }
        | BillboardProjectionOp::Destroy { handle } => *handle,
    })
}

const fn diagnostic_message(code: BillboardProjectionDiagnosticCode) -> &'static str {
    match code {
        BillboardProjectionDiagnosticCode::InvalidDescriptor => "billboard descriptor is invalid",
        BillboardProjectionDiagnosticCode::AssetMissing => "billboard resource is unavailable",
        BillboardProjectionDiagnosticCode::AssetKindMismatch => {
            "billboard resource has the wrong kind"
        }
        BillboardProjectionDiagnosticCode::UnknownHandle => "billboard handle is not active",
        BillboardProjectionDiagnosticCode::AnchorMissing => {
            "billboard entity anchor is unavailable"
        }
        BillboardProjectionDiagnosticCode::UnavailableHost => "billboard host is unavailable",
        BillboardProjectionDiagnosticCode::FontLoadFailed => "billboard font failed to load",
        BillboardProjectionDiagnosticCode::IconLoadFailed => "billboard icon failed to load",
        BillboardProjectionDiagnosticCode::HostFailure => "billboard host operation failed",
    }
}
