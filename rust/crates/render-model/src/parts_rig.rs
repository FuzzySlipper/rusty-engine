//! Parts rigs: 2D figures of posed pieces, drawn as one upright plane in the
//! world the way a sprite is.
//!
//! A rig's drawing (`DefinePartsRig`) is what never changes: its pages, and
//! each drawable's page UVs and triangles. An instance (`CreatePartsRig`) is
//! a node that faces the camera by its billboard mode, with a sprite's
//! lighting, alpha, depth and size options. It holds one or more views, each
//! a drawing seen from one heading, and each reading draws the view nearest
//! the bearing its camera sees the node from. A view's pose
//! (`SetPartsRigPose`) is what the Engine evaluated for it on a step: the
//! pieces in draw order and their posed vertices, which realizers draw until
//! the next pose of that view replaces it. A piece a clipping attachment cut
//! carries its own UVs and triangles.

use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::{
    valid_color, validate_asset_id, BillboardMode, RenderAssetError, RenderAssetKind, RenderLayer,
    RenderMetadata, SpriteAlphaMode, SpriteDepthPolicy, SpriteLightingMode,
    SpriteMaterialDescriptor, SpriteMaterialError, SpriteSizeMode, SpriteViewportPlacement,
    Transform,
};

/// One page a rig draws from: a texture, and whether its colour is
/// premultiplied by its alpha.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PartsRigPage {
    pub texture: String,
    pub premultiplied: bool,
    /// The page's normal map or height map (red), in the page's layout:
    /// what a rig lit by `AuthoredNormal` or `AuthoredDepth` reads. A page
    /// without one lights flat under an authored normal, and by its colour's
    /// gradient under authored depth.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// What one attachment frame draws with: its page, a page UV per vertex, and
/// triangles over those vertices.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PartsRigDrawable {
    pub page: u32,
    /// Page UVs, 0 to 1 with v down, one per posed vertex.
    pub uvs: Vec<[f32; 2]>,
    pub triangles: Vec<u32>,
}

/// A rig's drawing: what its poses draw with.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PartsRigAsset {
    pub id: String,
    pub pages: Vec<PartsRigPage>,
    /// Shared, so copies of the asset do not copy its geometry.
    pub drawables: Arc<[PartsRigDrawable]>,
    /// Its setup pose's bounds in its default skin, in rig units (min x,
    /// min y, max x, max y): the figure a figure dome spans
    /// (`PartsRigInstanceDescriptor::figure_dome`). Zero when it draws
    /// nothing.
    #[serde(default)]
    pub figure: [f32; 4],
}

#[derive(Debug, Clone, PartialEq)]
pub enum PartsRigAssetError {
    Asset(RenderAssetError),
    Texture {
        page: usize,
        error: RenderAssetError,
    },
}

impl PartsRigAsset {
    /// The ids it is named by and names. Its drawables are the posing
    /// core's, from a rig it read.
    pub fn validate(&self) -> Result<(), PartsRigAssetError> {
        validate_asset_id(&self.id, RenderAssetKind::PartsRig)
            .map_err(PartsRigAssetError::Asset)?;
        for (page, value) in self.pages.iter().enumerate() {
            for texture in std::iter::once(&value.texture).chain(&value.detail) {
                validate_asset_id(texture, RenderAssetKind::Texture)
                    .map_err(|error| PartsRigAssetError::Texture { page, error })?;
            }
        }
        Ok(())
    }
}

/// How a slot's piece reaches what is drawn behind it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PartsRigBlend {
    #[default]
    Normal,
    Additive,
    Multiply,
    Screen,
}

/// A piece a clipping attachment cut: it draws its own UVs and triangles
/// rather than its drawable's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PartsRigClipped {
    /// Its vertices: the next this many of the pose's vertices and of its
    /// `uvs`, after the clipped pieces before it.
    pub vertices: u32,
    /// Its triangle indices, over its own vertices: the next this many of
    /// the pose's `triangles`. 0 when the clip cut it all away.
    pub triangles: u32,
}

/// One drawn piece of a pose, in draw order.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PartsRigPiece {
    /// The asset's drawable it draws with, and the page it draws from: its
    /// posed vertices are the next `uvs.len()` of the pose's, after the
    /// pieces before it, unless it is clipped.
    pub drawable: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clipped: Option<PartsRigClipped>,
    pub blend: PartsRigBlend,
    /// The slot's colour times its attachment's, RGBA from 0 to 1, as
    /// authored (sRGB).
    pub color: [f32; 4],
    /// The slot's two-colour tint dark colour, as authored; black when it has
    /// none, which leaves the colour alone.
    pub dark: [f32; 3],
}

/// A rig's pose after one step.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PartsRigPose {
    /// The Engine presentation time the pose was evaluated at.
    pub seconds: f64,
    pub pieces: Arc<[PartsRigPiece]>,
    /// Posed vertices in rig units, x right and y up from the rig's origin,
    /// piece after piece.
    pub vertices: Arc<[[f32; 2]]>,
    /// The page UVs of clipped pieces' vertices, piece after piece.
    #[serde(default, skip_serializing_if = "<[_]>::is_empty")]
    pub uvs: Arc<[[f32; 2]]>,
    /// The triangles of clipped pieces, piece after piece.
    #[serde(default, skip_serializing_if = "<[_]>::is_empty")]
    pub triangles: Arc<[u32]>,
}

/// One view of a parts rig node: the drawing it shows from one heading.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PartsRigView {
    /// The view's drawing (`DefinePartsRig`).
    pub asset: String,
    /// The bearing it is seen from, in radians about the node's up axis from
    /// its +z toward its +x: 0 is a camera in front of the node. Each
    /// reading draws the view whose heading is nearest the bearing of its
    /// camera, the way the node's billboard mode faces it (the eye, or
    /// against the view's heading for an orthographic or `CylindricalView`
    /// camera).
    pub heading: f32,
    /// Drawn mirrored across the rig's vertical axis, as a negative x scale
    /// on the plane: one side's rig shows the other side.
    pub mirror: bool,
}

/// A parts rig placed in a rectangle of each reading's viewport, as a sprite
/// is (`SpriteViewportPlacement`): its `frame`, a fixed rectangle of the
/// rig's plane, is fitted into `rectangle`, and its pose moves inside the
/// frame without refitting it. It draws only inside its frame, as through a
/// window. The placement owns the rig's place and size
/// on screen: the node's transform, the rig's scale and size mode and its
/// billboard mode are not read, and it draws its first view, facing the
/// camera.
///
/// With a texel snap, the fit is the largest whole number of the target's
/// pixels per texel that fits (the exact fit where that is below one), and
/// the texel grid's lines land on pixel edges, so a 127-texel frame in a
/// 381-pixel square draws each texel as 3 by 3 pixels. A frame whose corners
/// lie on the rig's texel grid (whole texels from its origin) shows whole
/// texels at its edges.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PartsRigViewportPlacement {
    pub rectangle: SpriteViewportPlacement,
    /// Rig units, x right and y up from the rig's origin: min x, min y,
    /// max x, max y.
    pub frame: [f32; 4],
    /// A product UI element the rectangle follows: while the page reports a
    /// rect under this name (`RendererViewportAnchors`, as for an anchored
    /// camera view), that rect, taken in the view, is the rectangle's
    /// minimum and size; `rectangle` stands otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor: Option<String>,
}

impl PartsRigViewportPlacement {
    /// Checks a placement. Refused: a frame that is not finite, which a
    /// figure dome divides the rig's place by into the shading normal, and
    /// a rectangle a sprite's placement refuses (not finite). Perceived,
    /// drawn as given: a rectangle a sprite's placement perceives and a
    /// frame without a positive width and height (a degenerate quad; the
    /// dome falls back to each piece's region). An anchor is a name.
    pub fn validate(&self) -> Result<Option<PartsRigError>, PartsRigError> {
        let [x0, y0, x1, y1] = self.frame;
        if !self.frame.iter().all(|value| value.is_finite()) {
            return Err(PartsRigError::InvalidViewportPlacement);
        }
        let rectangle = self
            .rectangle
            .validate()
            .map_err(|_| PartsRigError::InvalidViewportPlacement)?;
        Ok((rectangle.is_some() || x1 <= x0 || y1 <= y0)
            .then_some(PartsRigError::InvalidViewportPlacement))
    }
}

/// The largest block of a parts rig's pixel grid, in output pixels: each
/// block's fragments average its side squared pixels (`effects.wgsl`
/// `grid_block`), a loop a larger block would run long enough to lose the
/// device.
pub const PARTS_RIG_PIXEL_GRID_MAX: u32 = 16;
/// The most colours a parts rig's palette names: each block's fragments
/// search all of them (`effects.wgsl` `grid_block`).
pub const PARTS_RIG_PALETTE_MAX: usize = 256;

fn half() -> f32 {
    0.5
}

/// One drawn parts rig: a node whose posed pieces lie on one plane through
/// its origin, turned to the camera by `billboard` as a sprite is.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PartsRigInstanceDescriptor {
    /// What it shows from each heading; one view is shown from every side.
    pub views: Vec<PartsRigView>,
    /// Metres per rig unit, or CSS pixels per rig unit for a pixel-sized
    /// rig, before the node's scale.
    pub scale: f32,
    pub size_mode: SpriteSizeMode,
    pub billboard: BillboardMode,
    /// Multiplies every piece's colour, linear.
    pub tint: [f32; 4],
    pub render_order: i32,
    pub depth: SpriteDepthPolicy,
    #[serde(default)]
    pub layer: RenderLayer,
    /// A sprite's material: its lighting, alpha, shadow policy, emission and
    /// authored facing. The pages are its colour, and their detail maps
    /// (`PartsRigPage::detail`) what authored normal and depth lighting
    /// read; the material names no texture, and softness and wind are a
    /// sprite's alone.
    #[serde(default)]
    pub material: SpriteMaterialDescriptor,
    /// Rig units per texel of the grid the figure draws on, for pixel art:
    /// each cell of the grid in the rig's plane shows the rig's colour at its
    /// centre. 0 draws it smooth.
    #[serde(default)]
    pub texel_snap: f32,
    /// Under `Synthetic` lighting, one dome spans the whole figure rather
    /// than each piece's page region, so neighbouring pieces shade as one
    /// surface: the drawn view's setup-pose bounds (`PartsRigAsset::figure`),
    /// or a placed rig's frame.
    #[serde(default)]
    pub figure_dome: bool,
    /// Drawn on a screen-pixel grid: the figure is drawn smooth and lit,
    /// then cut into square blocks of this many output pixels on a grid
    /// anchored at the projection of the rig's origin, each block the
    /// coverage-weighted average of the figure under it. 0 draws it as it
    /// is. A viewport-placed rig draws as it is.
    #[serde(default)]
    pub pixel_grid: u32,
    /// The share of a block the figure must cover for the block to draw,
    /// above 0 and at most 1; unread without a pixel grid.
    #[serde(default = "half")]
    pub pixel_coverage: f32,
    /// Linear colours each block takes the nearest of, by their sRGB
    /// values, matched after the lighting and before the view's finish;
    /// none keeps the blocks' own colours. Needs a pixel grid.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub palette: Vec<[f32; 3]>,
    /// Poses a second its clips are posed at, the time stepping by whole
    /// steps; 0 poses at every call that moves time.
    #[serde(default)]
    pub pose_rate: f32,
    /// Placed in a rectangle of the viewport rather than in the world.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub viewport_placement: Option<PartsRigViewportPlacement>,
    pub visible: bool,
    pub transform: Transform,
    pub metadata: RenderMetadata,
}

#[derive(Debug, Clone, PartialEq)]
pub enum PartsRigError {
    NoViews,
    InvalidHeading,
    Material(SpriteMaterialError),
    NonPositiveScale,
    InvalidTint,
    InvalidTexelSnap,
    /// A pixel grid beside a texel snap, of more than
    /// `PARTS_RIG_PIXEL_GRID_MAX` pixels, or with a coverage outside (0, 1].
    InvalidPixelGrid,
    /// More than `PARTS_RIG_PALETTE_MAX` colours, a colour that is not
    /// finite and non-negative, or a palette without a pixel grid.
    InvalidPalette,
    InvalidPoseRate,
    /// A viewport rectangle a sprite's placement perceives, or a frame that
    /// is not finite with a positive width and height.
    InvalidViewportPlacement,
    /// A sprite material option a rig does not draw: a texture (normal,
    /// depth, tint mask or emission map), softness or wind.
    UnsupportedMaterial,
}

impl PartsRigInstanceDescriptor {
    /// Checks a rig. Refused: no view (the first is drawn and posed); a
    /// scale that is not finite, zero or subnormal, which the rig's physics
    /// divides a move by (an infinite one makes the backdrop's far plane
    /// infinite); a non-finite tint or palette colour, which reaches the
    /// shaded colour; a pixel grid over `PARTS_RIG_PIXEL_GRID_MAX` or a
    /// palette over `PARTS_RIG_PALETTE_MAX`, loops each block's fragments
    /// run; a pose rate that is not finite, which poses a NaN time into its
    /// physics; any other value that is not finite (a heading, texel snap
    /// or pixel coverage), which reaches the frame diffs a scene snapshot
    /// cannot read back; what its material and placement refuse. Anything
    /// else it perceived is returned and drawn as given: a negative scale, a
    /// negative tint channel or an alpha over 1, a negative texel snap
    /// (drawn smooth), a pixel grid beside a snap or a coverage outside 0
    /// to 1, a palette without a grid (unread) or a negative colour, a
    /// negative pose rate (posed at every call), material options a rig
    /// does not draw, and its material's and placement's. Its view assets
    /// are the Engine's.
    pub fn validate(&self) -> Result<Option<PartsRigError>, PartsRigError> {
        let mut perceived = None;
        let mut perceive = |error| {
            perceived.get_or_insert(error);
        };
        if self.views.is_empty() {
            return Err(PartsRigError::NoViews);
        }
        if !self.views.iter().all(|view| view.heading.is_finite()) {
            return Err(PartsRigError::InvalidHeading);
        }
        if !self.scale.is_finite() || self.scale.abs() < f32::MIN_POSITIVE {
            return Err(PartsRigError::NonPositiveScale);
        }
        if self.scale < 0.0 {
            perceive(PartsRigError::NonPositiveScale);
        }
        if !self.tint.iter().all(|value| value.is_finite()) {
            return Err(PartsRigError::InvalidTint);
        }
        if !valid_color(self.tint) {
            perceive(PartsRigError::InvalidTint);
        }
        if !self.texel_snap.is_finite() {
            return Err(PartsRigError::InvalidTexelSnap);
        }
        if self.texel_snap < 0.0 {
            perceive(PartsRigError::InvalidTexelSnap);
        }
        if !self.pixel_coverage.is_finite() {
            return Err(PartsRigError::InvalidPixelGrid);
        }
        if self.pixel_grid > PARTS_RIG_PIXEL_GRID_MAX {
            return Err(PartsRigError::InvalidPixelGrid);
        }
        if (self.pixel_grid > 0 && self.texel_snap > 0.0)
            || (self.pixel_grid > 0 && !(self.pixel_coverage > 0.0 && self.pixel_coverage <= 1.0))
        {
            perceive(PartsRigError::InvalidPixelGrid);
        }
        if self.palette.len() > PARTS_RIG_PALETTE_MAX
            || !self.palette.iter().flatten().all(|value| value.is_finite())
        {
            return Err(PartsRigError::InvalidPalette);
        }
        if (!self.palette.is_empty() && self.pixel_grid == 0)
            || self.palette.iter().flatten().any(|value| *value < 0.0)
        {
            perceive(PartsRigError::InvalidPalette);
        }
        if !self.pose_rate.is_finite() {
            return Err(PartsRigError::InvalidPoseRate);
        }
        if self.pose_rate < 0.0 {
            perceive(PartsRigError::InvalidPoseRate);
        }
        if let Some(placement) = &self.viewport_placement {
            if let Some(error) = placement.validate()? {
                perceive(error);
            }
        }
        let material = &self.material;
        if material.normal_texture.is_some()
            || material.depth_texture.is_some()
            || material.tint_mask.is_some()
            || material.emission_map.is_some()
            || material.softness_metres > 0.0
            || material.wind_bend > 0.0
        {
            perceive(PartsRigError::UnsupportedMaterial);
        }
        // Its authored lighting reads its pages' detail maps, not a texture
        // the material names; the rest of the material is a sprite's.
        let material = SpriteMaterialDescriptor {
            lighting: match material.lighting {
                SpriteLightingMode::AuthoredNormal | SpriteLightingMode::AuthoredDepth => {
                    SpriteLightingMode::Unlit
                }
                lighting => lighting,
            },
            normal_texture: None,
            depth_texture: None,
            ..material.clone()
        }
        .validate()
        .map_err(PartsRigError::Material)?;
        if let Some(error) = material {
            perceive(PartsRigError::Material(error));
        }
        Ok(perceived)
    }

    /// Whether the rig draws over what is behind it rather than solid.
    pub fn blended(&self) -> bool {
        self.material.alpha == SpriteAlphaMode::Blend || self.tint[3] < 1.0
    }
}

/// The view of `views` a camera seeing the node from `bearing` (radians
/// about its up axis from its +z toward its +x) draws: the one whose heading
/// is nearest, the first of equally near ones.
pub fn parts_rig_view(views: &[PartsRigView], bearing: f32) -> usize {
    let distance = |heading: f32| {
        let turn = (bearing - heading).rem_euclid(std::f32::consts::TAU);
        turn.min(std::f32::consts::TAU - turn)
    };
    let mut nearest = 0;
    for (index, view) in views.iter().enumerate().skip(1) {
        if distance(view.heading) < distance(views[nearest].heading) {
            nearest = index;
        }
    }
    nearest
}

/// A camera as a parts rig's placement reads it: where its eye is and its
/// axes in the world (right, up, and the way it looks), and whether it is
/// orthographic.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PartsRigCamera {
    pub eye: [f32; 3],
    pub right: [f32; 3],
    pub up: [f32; 3],
    pub forward: [f32; 3],
    pub orthographic: bool,
}

/// A point of a world-sized parts rig as one camera's reading draws it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PartsRigPlacedPoint {
    /// The view that reading draws.
    pub view: usize,
    pub world: [f32; 3],
}

fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn scaled(a: [f32; 3], by: f32) -> [f32; 3] {
    a.map(|v| v * by)
}

fn length(a: [f32; 3]) -> f32 {
    dot(a, a).sqrt()
}

/// The way an upright plane faces, level and of unit length: `toward` (the
/// eye, or against the view) with its height dropped, turned back toward
/// `authored`, the node's own facing, by `keep` of the angle between them.
/// The angle is taken the short way round the plane, so the result stays
/// within `keep` times 90 degrees of `toward` and the plane shows its front.
/// Looking straight up or down leaves no level `toward`, and the authored
/// facing stands. Sprites and parts rigs turn by it (render-wgpu, and
/// `effects.wgsl` `upright_facing`, which is the same).
pub fn upright_facing(toward: [f32; 3], authored: [f32; 3], keep: f32) -> [f32; 3] {
    let level = |facing: [f32; 3]| {
        let facing = [facing[0], 0.0, facing[2]];
        let length = length(facing);
        (length * length > f32::EPSILON).then(|| scaled(facing, 1.0 / length))
    };
    let authored = level(authored).unwrap_or([0.0, 0.0, 1.0]);
    let Some(toward) = level(toward) else {
        return authored;
    };
    if keep <= 0.0 {
        return toward;
    }
    let mut angle = cross(toward, authored)[1].atan2(dot(toward, authored));
    if angle > std::f32::consts::FRAC_PI_2 {
        angle -= std::f32::consts::PI;
    } else if angle < -std::f32::consts::FRAC_PI_2 {
        angle += std::f32::consts::PI;
    }
    // Turned about +y by `angle * keep`.
    let (sin, cos) = (angle * keep.min(1.0)).sin_cos();
    [
        cos * toward[0] + sin * toward[2],
        toward[1],
        -sin * toward[0] + cos * toward[2],
    ]
}

/// A node matrix taken apart as realizers do: the plane's axes scaled by
/// the rig's scale, the position, the signed scale (a reflection is a
/// negative x) and the rotation's x and z axes.
struct NodeFrame {
    position: [f32; 3],
    c0: [f32; 3],
    c1: [f32; 3],
    scale: [f32; 3],
    r0: [f32; 3],
    r2: [f32; 3],
}

impl NodeFrame {
    fn new(world: &[[f32; 4]; 4], rig_scale: f32) -> NodeFrame {
        let column = |k: usize| scaled([world[k][0], world[k][1], world[k][2]], rig_scale);
        let (c0, c1, c2) = (column(0), column(1), column(2));
        let sign = if dot(cross(c0, c1), c2) < 0.0 {
            -1.0
        } else {
            1.0
        };
        let scale = [sign * length(c0), length(c1), length(c2)];
        let axis = |c: [f32; 3], s: f32| if s == 0.0 { c } else { scaled(c, 1.0 / s) };
        NodeFrame {
            position: [world[3][0], world[3][1], world[3][2]],
            c0,
            c1,
            scale,
            r0: axis(c0, scale[0]),
            r2: axis(c2, scale[2]),
        }
    }
}

impl PartsRigInstanceDescriptor {
    /// The direction `camera` sees a node at `position` from, the way the
    /// billboard mode turns to it: toward the eye, or against the view for
    /// an orthographic camera or `CylindricalView`.
    fn toward(&self, position: [f32; 3], camera: &PartsRigCamera) -> [f32; 3] {
        if self.billboard == BillboardMode::CylindricalView || camera.orthographic {
            scaled(camera.forward, -1.0)
        } else {
            sub(camera.eye, position)
        }
    }

    fn view_from(&self, frame: &NodeFrame, camera: &PartsRigCamera) -> usize {
        if self.views.len() < 2 || self.viewport_placement.is_some() {
            return 0;
        }
        let toward = self.toward(frame.position, camera);
        parts_rig_view(
            &self.views,
            dot(toward, frame.r0).atan2(dot(toward, frame.r2)),
        )
    }

    /// The view `camera`'s reading draws, with the node at `world` (a
    /// column-major matrix): the one whose heading is nearest the bearing
    /// it sees the node from, or the first for a rig placed in the viewport.
    pub fn view_seen(&self, world: &[[f32; 4]; 4], camera: &PartsRigCamera) -> usize {
        self.view_from(&NodeFrame::new(world, 1.0), camera)
    }

    /// Where `point` of the rig's plane (rig units, x right and y up, as
    /// authored) lies in the world as `camera`'s reading draws the rig, with
    /// its node at `world` (a column-major matrix): the view that reading
    /// picks, that view's mirror, and the plane turned by the billboard
    /// mode, as realizers place it. None for a pixel-sized rig or one placed
    /// in the viewport, whose size follows the reading's viewport.
    pub fn place_point(
        &self,
        world: &[[f32; 4]; 4],
        camera: &PartsRigCamera,
        point: [f32; 2],
    ) -> Option<PartsRigPlacedPoint> {
        if self.size_mode == SpriteSizeMode::Pixel
            || self.viewport_placement.is_some()
            || self.views.is_empty()
        {
            return None;
        }
        let frame = NodeFrame::new(world, self.scale);
        let NodeFrame {
            position,
            c0,
            c1,
            scale,
            r2,
            ..
        } = frame;
        let view = self.view_from(&frame, camera);
        let mirror = if self.views[view].mirror { -1.0 } else { 1.0 };
        let [x, y] = [point[0] * mirror, point[1]];
        let (right, up) = match self.billboard {
            BillboardMode::None => {
                let world = [0, 1, 2].map(|k| position[k] + c0[k] * x + c1[k] * y);
                return Some(PartsRigPlacedPoint { view, world });
            }
            BillboardMode::Spherical => (camera.right, camera.up),
            BillboardMode::Cylindrical | BillboardMode::CylindricalView => {
                let toward = self.toward(position, camera);
                let forward = upright_facing(toward, r2, self.material.authored_facing);
                let right = cross([0.0, 1.0, 0.0], forward);
                (scaled(right, 1.0 / length(right)), [0.0, 1.0, 0.0])
            }
        };
        let world = [0, 1, 2].map(|k| position[k] + right[k] * scale[0] * x + up[k] * scale[1] * y);
        Some(PartsRigPlacedPoint { view, world })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view(heading: f32) -> PartsRigView {
        PartsRigView {
            asset: "parts-rig/a".to_owned(),
            heading,
            mirror: false,
        }
    }

    #[test]
    fn a_camera_draws_the_view_nearest_its_bearing_the_short_way_round() {
        use std::f32::consts::{FRAC_PI_2, PI};
        let views = [view(0.0), view(FRAC_PI_2), view(PI), view(-FRAC_PI_2)];
        assert_eq!(parts_rig_view(&views, 0.2), 0);
        assert_eq!(parts_rig_view(&views, -0.2), 0);
        assert_eq!(parts_rig_view(&views, 1.4), 1);
        assert_eq!(parts_rig_view(&views, 3.0), 2);
        assert_eq!(parts_rig_view(&views, -3.0), 2);
        assert_eq!(parts_rig_view(&views, 4.8), 3, "past a full half turn");
        assert_eq!(parts_rig_view(&views, -1.7), 3);
        assert_eq!(
            parts_rig_view(&views[..1], 2.0),
            0,
            "one view shows from every side"
        );
    }

    fn rig() -> PartsRigInstanceDescriptor {
        PartsRigInstanceDescriptor {
            views: vec![view(0.0)],
            scale: 1.0,
            size_mode: SpriteSizeMode::World,
            billboard: BillboardMode::Cylindrical,
            tint: [1.0; 4],
            render_order: 0,
            depth: SpriteDepthPolicy::Default,
            layer: RenderLayer::Scene,
            material: SpriteMaterialDescriptor::default(),
            texel_snap: 0.0,
            figure_dome: false,
            pixel_grid: 2,
            pixel_coverage: 0.5,
            palette: vec![[0.2, 0.4, 0.6]],
            pose_rate: 8.0,
            viewport_placement: None,
            visible: true,
            transform: Transform::IDENTITY,
            metadata: RenderMetadata::default(),
        }
    }

    #[test]
    fn a_pixel_grid_bounds_its_block_and_palette_and_draws_the_rest_as_given() {
        assert_eq!(rig().validate(), Ok(None));
        let checked = |edit: fn(&mut PartsRigInstanceDescriptor)| {
            let mut rig = rig();
            edit(&mut rig);
            rig.validate()
        };
        assert_eq!(
            checked(|rig| rig.texel_snap = 1.0),
            Ok(Some(PartsRigError::InvalidPixelGrid))
        );
        assert_eq!(
            checked(|rig| rig.pixel_grid = 17),
            Err(PartsRigError::InvalidPixelGrid)
        );
        assert_eq!(
            checked(|rig| rig.pixel_coverage = 0.0),
            Ok(Some(PartsRigError::InvalidPixelGrid))
        );
        assert_eq!(
            checked(|rig| rig.pixel_coverage = 1.5),
            Ok(Some(PartsRigError::InvalidPixelGrid))
        );
        assert_eq!(
            checked(|rig| rig.pixel_grid = 0),
            Ok(Some(PartsRigError::InvalidPalette))
        );
        assert_eq!(
            checked(|rig| rig.palette = vec![[0.5; 3]; PARTS_RIG_PALETTE_MAX + 1]),
            Err(PartsRigError::InvalidPalette)
        );
        assert_eq!(
            checked(|rig| rig.palette[0][1] = f32::NAN),
            Err(PartsRigError::InvalidPalette)
        );
        assert_eq!(
            checked(|rig| rig.pose_rate = -1.0),
            Ok(Some(PartsRigError::InvalidPoseRate))
        );
        assert_eq!(
            checked(|rig| rig.pose_rate = f32::INFINITY),
            Err(PartsRigError::InvalidPoseRate)
        );
        assert_eq!(
            checked(|rig| rig.pose_rate = f32::NAN),
            Err(PartsRigError::InvalidPoseRate)
        );
        assert_eq!(
            checked(|rig| rig.scale = f32::INFINITY),
            Err(PartsRigError::NonPositiveScale)
        );
        assert_eq!(
            checked(|rig| rig.views[0].heading = f32::NAN),
            Err(PartsRigError::InvalidHeading)
        );
        assert_eq!(
            checked(|rig| rig.texel_snap = f32::INFINITY),
            Err(PartsRigError::InvalidTexelSnap)
        );
        assert_eq!(
            checked(|rig| rig.scale = 0.0),
            Err(PartsRigError::NonPositiveScale)
        );
        assert_eq!(
            checked(|rig| rig.scale = -2.0),
            Ok(Some(PartsRigError::NonPositiveScale))
        );
    }
}
