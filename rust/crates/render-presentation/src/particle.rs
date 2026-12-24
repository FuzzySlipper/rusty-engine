use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use render_model::RenderAssetKind;
use serde::{de::Error as _, Deserialize, Deserializer, Serialize, Serializer};

use crate::{
    verify_asset, PresentationAssetError, PresentationAssetLookup, PresentationOp,
    PresentationOpMeta,
};

const MAX_PARTICLE_DIAGNOSTICS: usize = 128;
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ParticleEmitterHandle(u64);

impl ParticleEmitterHandle {
    pub const fn new(raw: u64) -> Self {
        Self(raw)
    }

    pub const fn raw(self) -> u64 {
        self.0
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum ParticleAnchor {
    World {
        position: [f32; 3],
    },
    EntityAttached {
        entity: u64,
        offset: [f32; 3],
    },
    /// Each is born `offset` from one of a list's places
    /// ([`ParticleProjectionOp::SetPlaces`]), and with `scaled` as large as
    /// the place says.
    Places {
        list: u64,
        offset: [f32; 3],
        scaled: bool,
    },
}

/// One of a list's places, that particles are born at.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParticlePlace {
    pub position: [f32; 3],
    /// They are born up to this far to either side along x and z.
    pub half_width: f32,
    /// Its share of all that are born, beside the other places' weights.
    pub weight: f32,
    /// How large what is born there is: every length times this, 0 for 1.
    /// Speeds and lifetimes go with its root, so that it looks as the same
    /// thing of that size does.
    pub scale: f32,
    /// How the air there moves along x and z beside the scene's wind, in
    /// metres per second at an emitter's wind of 1.
    pub wind: [f32; 2],
}

impl ParticleAnchor {
    /// The entity the anchor follows, if it follows one.
    pub fn entity(&self) -> Option<u64> {
        match self {
            Self::World { .. } | Self::Places { .. } => None,
            Self::EntityAttached { entity, .. } => Some(*entity),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ParticleSpriteRef {
    pub asset: String,
    pub identity: String,
    pub frame_count: u16,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum ParticleVisual {
    Billboard {
        sprite: ParticleSpriteRef,
    },
    Cube,
    /// A billboard of one of the Engine's own pictures.
    Shape {
        shape: ParticleShape,
    },
}

/// A picture the Engine has for particles, in four variants; a flame's plays.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ParticleShape {
    Puff,
    Glow,
    Flash,
    Leaf,
    Flame,
}

impl ParticleShape {
    /// Whether its frames follow one another; else each particle shows one.
    pub fn plays(self) -> bool {
        self == Self::Flame
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ParticleCollisionLimitBehavior {
    Sleep,
    Kill,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum ParticleCollisionVolume {
    Plane {
        normal: [f32; 3],
        offset: f32,
    },
    Aabb {
        minimum: [f32; 3],
        maximum: [f32; 3],
    },
}

/// How a flat particle stands.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ParticleFacing {
    /// Toward the eye, spinning about its line of sight.
    #[default]
    Eye,
    /// Toward the eye, its top the way it flies: sparks, drops and rain.
    Velocity,
    /// As a thing in the world that tumbles as it spins, and lies flat where
    /// it comes to rest: leaves, paper and ash.
    World,
}

/// Where particles are born about their anchor, how the air has them, and
/// how they turn. All zero is a point, still air, and no turning.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct ParticleMotion {
    /// Half the size of the box they are born in, or of the ball in it.
    pub spawn_half_extents: [f32; 3],
    pub spawn_ball: bool,
    /// A cone they fly out in, over their own velocities: its middle (any
    /// length; none is up), half its angle (180 is every way), and their
    /// speeds.
    pub cone_direction: [f32; 3],
    pub cone_degrees: f32,
    pub cone_speed: [f32; 2],
    /// The share of the anchor's own velocity they set out with.
    pub anchor_velocity: f32,
    /// How fast the air has them, by the share of the difference a second:
    /// at 0 no air moves them, at 5 they go with it in a blink.
    pub drag: f32,
    /// The share of the scene's wind the air about them has.
    pub wind: f32,
    /// How fast the air about them eddies, in metres per second, and how
    /// wide the eddies are.
    pub turbulence: f32,
    pub turbulence_metres: f32,
    pub facing: ParticleFacing,
    /// How long a streak one facing the way it flies draws, by the seconds
    /// it flies along it.
    pub stretch_seconds: f32,
    /// The range their turning is drawn from, and whether they begin turned
    /// any way.
    pub spin_degrees_per_second: [f32; 2],
    pub turned: bool,
    /// How much smaller, or darker, than told one may be, from 0 to 1.
    pub size_spread: f32,
    pub shade_spread: f32,
    /// Each shows one frame of its sprite, drawn by itself, instead of
    /// playing them.
    pub any_frame: bool,
}

impl ParticleMotion {
    fn values(&self) -> impl Iterator<Item = f32> {
        (self.spawn_half_extents.into_iter())
            .chain(self.cone_direction)
            .chain(self.cone_speed)
            .chain(self.spin_degrees_per_second)
            .chain([
                self.cone_degrees,
                self.anchor_velocity,
                self.drag,
                self.wind,
                self.turbulence,
                self.turbulence_metres,
                self.stretch_seconds,
                self.size_spread,
                self.shade_spread,
            ])
    }

    fn in_range(&self) -> bool {
        self.spawn_half_extents.iter().all(|half| *half >= 0.0)
            && in_range(self.cone_degrees, 0.0, 180.0)
            && self.cone_speed[0] <= self.cone_speed[1]
            && self.spin_degrees_per_second[0] <= self.spin_degrees_per_second[1]
            && self.drag >= 0.0
            && self.turbulence >= 0.0
            && self.turbulence_metres >= 0.0
            && self.stretch_seconds >= 0.0
            && in_range(self.size_spread, 0.0, 1.0)
            && in_range(self.shade_spread, 0.0, 1.0)
    }
}

/// Approximate presentation-only collision captured relative to each particle's
/// spawn anchor, and with `world` of what the scene draws. It is
/// deliberately independent of the live collision world.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ParticleCollisionDescriptor {
    pub radius: f32,
    pub restitution: f32,
    pub friction: f32,
    pub maximum_impacts: u16,
    pub sleep_speed: f32,
    pub limit_behavior: ParticleCollisionLimitBehavior,
    pub volumes: Vec<ParticleCollisionVolume>,
    /// Whether they meet what the scene draws, as well as the volumes.
    #[serde(default)]
    pub world: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ParticleScalarKey {
    pub age: f32,
    pub value: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ParticleColorKey {
    pub age: f32,
    pub color: [f32; 4],
}

/// What a billboard particle's size curve measures. Cube particles always
/// take their size as a world edge length.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ParticleSizeMode {
    /// A fixed size on screen at any distance: 24 CSS pixels per unit.
    #[default]
    Screen,
    /// A world edge length in metres, smaller with distance.
    World,
}

/// How a billboard particle's colour reaches the frame. Cubes always blend
/// by alpha.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ParticleBlendMode {
    /// Over what is behind it by its alpha.
    #[default]
    Alpha,
    /// Added to what is behind it, premultiplied by its alpha: flames,
    /// sparks and glows.
    Additive,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ParticleEmitterDescriptor {
    pub anchor: ParticleAnchor,
    pub visual: ParticleVisual,
    pub size_mode: ParticleSizeMode,
    pub blend: ParticleBlendMode,
    /// Over how many metres a billboard fades out as it nears the opaque
    /// scene behind it; 0 draws it with a hard depth edge.
    pub softness_metres: f32,
    /// The scene lights it: its colours are what it reflects of the lights
    /// with their shadows, the indirect light volume, and the ambient and sky
    /// light where that does not reach; a billboard takes them from all round,
    /// a cube on its faces. False draws its colours as they are.
    pub lit: bool,
    pub rate_per_second: f32,
    pub burst_count: u32,
    pub lifetime_seconds: [f32; 2],
    pub velocity_min: [f32; 3],
    pub velocity_max: [f32; 3],
    pub acceleration: [f32; 3],
    pub size_curve: Vec<ParticleScalarKey>,
    pub color_curve: Vec<ParticleColorKey>,
    pub flipbook_frames_per_second: f32,
    pub seed: u64,
    pub max_particles: u32,
    pub visible: bool,
    pub collision: Option<ParticleCollisionDescriptor>,
    pub motion: ParticleMotion,
    /// Drawn in the backdrop (`RenderLayer::Backdrop`) by the backdrop
    /// camera, not in the world: its anchor, velocities, acceleration and
    /// sizes are in backdrop units (a smoke column on the skyline at
    /// 1:1000).
    pub backdrop: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ParticleEmitterDescriptorWire {
    anchor: ParticleAnchor,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    visual: Option<ParticleVisual>,
    /// Legacy v1 sprite form. New writers always emit `visual`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sprite: Option<ParticleSpriteRef>,
    #[serde(default)]
    size_mode: ParticleSizeMode,
    #[serde(default)]
    blend: ParticleBlendMode,
    #[serde(default)]
    softness_metres: f32,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    lit: bool,
    rate_per_second: f32,
    burst_count: u32,
    lifetime_seconds: [f32; 2],
    velocity_min: [f32; 3],
    velocity_max: [f32; 3],
    acceleration: [f32; 3],
    size_curve: Vec<ParticleScalarKey>,
    color_curve: Vec<ParticleColorKey>,
    flipbook_frames_per_second: f32,
    seed: u64,
    max_particles: u32,
    visible: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    collision: Option<ParticleCollisionDescriptor>,
    #[serde(default)]
    motion: ParticleMotion,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    backdrop: bool,
}

impl Serialize for ParticleEmitterDescriptor {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        ParticleEmitterDescriptorWire {
            anchor: self.anchor.clone(),
            visual: Some(self.visual.clone()),
            sprite: None,
            size_mode: self.size_mode,
            blend: self.blend,
            softness_metres: self.softness_metres,
            lit: self.lit,
            rate_per_second: self.rate_per_second,
            burst_count: self.burst_count,
            lifetime_seconds: self.lifetime_seconds,
            velocity_min: self.velocity_min,
            velocity_max: self.velocity_max,
            acceleration: self.acceleration,
            size_curve: self.size_curve.clone(),
            color_curve: self.color_curve.clone(),
            flipbook_frames_per_second: self.flipbook_frames_per_second,
            seed: self.seed,
            max_particles: self.max_particles,
            visible: self.visible,
            collision: self.collision.clone(),
            motion: self.motion,
            backdrop: self.backdrop,
        }
        .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for ParticleEmitterDescriptor {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let wire = ParticleEmitterDescriptorWire::deserialize(deserializer)?;
        let visual = match (wire.visual, wire.sprite) {
            (Some(visual), None) => visual,
            (None, Some(sprite)) => ParticleVisual::Billboard { sprite },
            (Some(_), Some(_)) => {
                return Err(D::Error::custom(
                    "particle descriptor must not contain both visual and legacy sprite",
                ));
            }
            (None, None) => {
                return Err(D::Error::custom(
                    "particle descriptor requires visual or legacy sprite",
                ));
            }
        };
        Ok(Self {
            anchor: wire.anchor,
            visual,
            size_mode: wire.size_mode,
            blend: wire.blend,
            softness_metres: wire.softness_metres,
            lit: wire.lit,
            rate_per_second: wire.rate_per_second,
            burst_count: wire.burst_count,
            lifetime_seconds: wire.lifetime_seconds,
            velocity_min: wire.velocity_min,
            velocity_max: wire.velocity_max,
            acceleration: wire.acceleration,
            size_curve: wire.size_curve,
            color_curve: wire.color_curve,
            flipbook_frames_per_second: wire.flipbook_frames_per_second,
            seed: wire.seed,
            max_particles: wire.max_particles,
            visible: wire.visible,
            collision: wire.collision,
            motion: wire.motion,
            backdrop: wire.backdrop,
        })
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ParticleEmitterPatch {
    pub anchor: Option<ParticleAnchor>,
    pub visual: Option<ParticleVisual>,
    /// Legacy source/JSON compatibility. Prefer `visual` for new callers.
    pub sprite: Option<ParticleSpriteRef>,
    pub size_mode: Option<ParticleSizeMode>,
    pub blend: Option<ParticleBlendMode>,
    pub softness_metres: Option<f32>,
    pub lit: Option<bool>,
    pub rate_per_second: Option<f32>,
    pub burst_count: Option<u32>,
    pub lifetime_seconds: Option<[f32; 2]>,
    pub velocity_min: Option<[f32; 3]>,
    pub velocity_max: Option<[f32; 3]>,
    pub acceleration: Option<[f32; 3]>,
    pub size_curve: Option<Vec<ParticleScalarKey>>,
    pub color_curve: Option<Vec<ParticleColorKey>>,
    pub flipbook_frames_per_second: Option<f32>,
    pub max_particles: Option<u32>,
    pub visible: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_present_nullable"
    )]
    pub collision: Option<Option<ParticleCollisionDescriptor>>,
    pub motion: Option<ParticleMotion>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "op",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ParticleProjectionOp {
    Emit {
        signal_id: String,
        descriptor: ParticleEmitterDescriptor,
    },
    Create {
        handle: ParticleEmitterHandle,
        descriptor: ParticleEmitterDescriptor,
    },
    Update {
        handle: ParticleEmitterHandle,
        patch: ParticleEmitterPatch,
    },
    Destroy {
        handle: ParticleEmitterHandle,
    },
    /// The places emitters anchored to `list` give birth at from now on; none
    /// takes the list away. What lives goes on as it was born.
    SetPlaces {
        list: u64,
        places: Arc<[ParticlePlace]>,
    },
    /// Every place in the world is `offset` further on: living particles move
    /// with it. Emitters' own anchors and lists of places stay as they were
    /// given.
    Shift {
        offset: [f32; 3],
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ParticleProjectionDiagnosticCode {
    InvalidDescriptor,
    AssetMissing,
    AssetKindMismatch,
    DuplicateSignal,
    UnknownHandle,
    AnchorMissing,
    BudgetExceeded,
    UnavailableHost,
    SpriteLoadFailed,
    HostFailure,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ParticleProjectionDiagnostic {
    pub code: ParticleProjectionDiagnosticCode,
    pub sequence: u32,
    pub handle: Option<ParticleEmitterHandle>,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ParticleProjectionReadout {
    pub active_emitters: u32,
    pub reserved_particles: u32,
    pub referenced_sprites: u32,
    pub emitted_bursts: u64,
    pub diagnostics: Vec<ParticleProjectionDiagnostic>,
}

/// Bounded admission fact for one direct cosmetic burst. Direct bursts do not
/// reserve retained-emitter capacity, but are limited by the currently free
/// retained-particle budget so the product can make a deterministic cosmetic
/// decision without losing its callback.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParticleEmissionAdmission {
    pub outcome: ParticleEmissionAdmissionOutcome,
    pub requested_particles: u32,
    pub admitted_particles: u32,
    pub reserved_particles: u32,
    pub max_reserved_particles: u32,
    /// What the burst's descriptor asks for outside its range, drawn as
    /// given ([`ParticleProjector::project`]).
    pub perceived: Option<&'static str>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParticleEmissionAdmissionOutcome {
    Admitted,
    Dropped,
    Clamped,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParticleProjectionLimits {
    /// Particles the projector reserves at once across retained emitters and
    /// bursts, all simulated by the renderer. Optional bursts are clamped or
    /// dropped at this budget; retained emitters must fit in it.
    pub max_reserved_particles: u32,
}

impl Default for ParticleProjectionLimits {
    fn default() -> Self {
        Self {
            max_reserved_particles: 262_144,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ParticleProjector {
    limits: ParticleProjectionLimits,
    active: BTreeMap<ParticleEmitterHandle, ParticleEmitterDescriptor>,
    places: BTreeMap<u64, Arc<[ParticlePlace]>>,
    /// Sum of `max_particles` over `active`. Every insert keeps it within
    /// `max_reserved_particles`, so it never overflows.
    reserved_particles: u32,
    referenced_sprites: BTreeSet<String>,
    emitted_bursts: u64,
    diagnostics: Vec<ParticleProjectionDiagnostic>,
}

impl Default for ParticleProjector {
    fn default() -> Self {
        Self::new(ParticleProjectionLimits::default())
    }
}

impl ParticleProjector {
    pub fn new(limits: ParticleProjectionLimits) -> Self {
        Self {
            limits,
            active: BTreeMap::new(),
            places: BTreeMap::new(),
            reserved_particles: 0,
            referenced_sprites: BTreeSet::new(),
            emitted_bursts: 0,
            diagnostics: Vec::new(),
        }
    }

    /// Apply one operation to the retained emitters, with what its
    /// descriptor asks for outside its range, drawn as given, for the caller
    /// to warn of. Each operation validates before it mutates, so a refusal
    /// leaves every entry as it was.
    pub fn project(
        &mut self,
        assets: &impl PresentationAssetLookup,
        meta: PresentationOpMeta,
        op: ParticleProjectionOp,
    ) -> Result<(PresentationOp, Option<&'static str>), ParticleProjectionDiagnostic> {
        match self.validate_and_apply(assets, &op) {
            Ok(perceived) => Ok((PresentationOp::Particle { meta, op }, perceived)),
            Err(code) => {
                let diagnostic = ParticleProjectionDiagnostic {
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

    /// Projects a direct cosmetic burst with an explicit admission receipt.
    /// A descriptor is checked as [`Self::project`] checks one; budget
    /// pressure clamps or drops the burst.
    pub fn project_optional_emit(
        &mut self,
        assets: &impl PresentationAssetLookup,
        meta: PresentationOpMeta,
        signal_id: String,
        descriptor: ParticleEmitterDescriptor,
    ) -> Result<(ParticleEmissionAdmission, Option<PresentationOp>), ParticleProjectionDiagnostic>
    {
        let requested_particles = descriptor.burst_count;
        let reserved_particles = self.reserved_particles;
        let available_particles = self
            .limits
            .max_reserved_particles
            .saturating_sub(reserved_particles);

        let perceived = match self.validate_descriptor(assets, &descriptor) {
            Ok(perceived) => perceived,
            Err(code) => return Err(self.retain_optional_emit_diagnostic(code, meta.sequence)),
        };

        // The renderer spawns no more of a burst than its maximum, so a
        // burst over it is cut to it here and reported so.
        let deliverable_particles = requested_particles.min(descriptor.max_particles);
        let mut admitted_descriptor = descriptor;
        let (outcome, admitted_particles) = if available_particles == 0 {
            (ParticleEmissionAdmissionOutcome::Dropped, 0)
        } else if deliverable_particles < requested_particles
            || requested_particles > available_particles
        {
            let admitted = deliverable_particles.min(available_particles);
            admitted_descriptor.burst_count = admitted;
            let outcome = if admitted == 0 {
                ParticleEmissionAdmissionOutcome::Dropped
            } else {
                ParticleEmissionAdmissionOutcome::Clamped
            };
            (outcome, admitted)
        } else {
            (
                ParticleEmissionAdmissionOutcome::Admitted,
                requested_particles,
            )
        };
        let admission = ParticleEmissionAdmission {
            outcome,
            requested_particles,
            admitted_particles,
            reserved_particles,
            max_reserved_particles: self.limits.max_reserved_particles,
            perceived,
        };
        if admitted_particles == 0 {
            return Ok((admission, None));
        }

        self.track_visual(&admitted_descriptor.visual);
        self.emitted_bursts = self.emitted_bursts.saturating_add(1);
        let op = ParticleProjectionOp::Emit {
            signal_id,
            descriptor: admitted_descriptor,
        };
        Ok((admission, Some(PresentationOp::Particle { meta, op })))
    }

    pub fn descriptor(&self, handle: ParticleEmitterHandle) -> Option<&ParticleEmitterDescriptor> {
        self.active.get(&handle)
    }

    /// The entities retained emitters are attached to.
    pub fn followed_entities(&self) -> impl Iterator<Item = u64> + '_ {
        self.active
            .values()
            .filter_map(|descriptor| descriptor.anchor.entity())
    }

    /// Iterates retained emitters in stable handle order for a baseline.
    /// Direct `Emit` signals are deliberately not retained and do not appear.
    pub fn active_emitters(
        &self,
    ) -> impl Iterator<Item = (ParticleEmitterHandle, &ParticleEmitterDescriptor)> + '_ {
        self.active
            .iter()
            .map(|(&handle, descriptor)| (handle, descriptor))
    }

    /// The lists of places emitters are born at, for a baseline.
    pub fn places(&self) -> impl Iterator<Item = (u64, &Arc<[ParticlePlace]>)> + '_ {
        self.places.iter().map(|(&list, places)| (list, places))
    }

    pub fn readout(&self) -> ParticleProjectionReadout {
        ParticleProjectionReadout {
            active_emitters: self.active.len() as u32,
            reserved_particles: self.reserved_particles,
            referenced_sprites: self.referenced_sprites.len() as u32,
            emitted_bursts: self.emitted_bursts,
            diagnostics: self.diagnostics.clone(),
        }
    }

    pub fn reset(&mut self) {
        let limits = self.limits;
        *self = Self::new(limits);
    }

    fn retain_diagnostic(&mut self, diagnostic: ParticleProjectionDiagnostic) {
        if let Some(index) = self.diagnostics.iter().position(|existing| {
            existing.code == diagnostic.code
                && existing.handle == diagnostic.handle
                && existing.message == diagnostic.message
        }) {
            self.diagnostics[index] = diagnostic;
            return;
        }
        if self.diagnostics.len() == MAX_PARTICLE_DIAGNOSTICS {
            self.diagnostics.remove(0);
        }
        self.diagnostics.push(diagnostic);
    }

    fn retain_optional_emit_diagnostic(
        &mut self,
        code: ParticleProjectionDiagnosticCode,
        sequence: u32,
    ) -> ParticleProjectionDiagnostic {
        let diagnostic = ParticleProjectionDiagnostic {
            code,
            sequence,
            handle: None,
            message: diagnostic_message(code).to_string(),
        };
        self.retain_diagnostic(diagnostic.clone());
        diagnostic
    }

    fn validate_and_apply(
        &mut self,
        assets: &impl PresentationAssetLookup,
        op: &ParticleProjectionOp,
    ) -> Result<Option<&'static str>, ParticleProjectionDiagnosticCode> {
        let perceived = match op {
            // A burst of 0 spawns nothing; its signal is a label.
            ParticleProjectionOp::Emit { descriptor, .. } => {
                let perceived = self.validate_descriptor(assets, descriptor)?;
                self.track_visual(&descriptor.visual);
                self.emitted_bursts = self.emitted_bursts.saturating_add(1);
                perceived
            }
            // Creating a live handle replaces its emitter and reservation.
            ParticleProjectionOp::Create { handle, descriptor } => {
                let perceived = self.validate_descriptor(assets, descriptor)?;
                let replaced = self
                    .active
                    .get(handle)
                    .map_or(0, |current| current.max_particles);
                // A zero rate is a paused emitter: it keeps its handle and
                // reservation and spawns nothing.
                let reserved = (self.reserved_particles - replaced)
                    .checked_add(descriptor.max_particles)
                    .filter(|reserved| *reserved <= self.limits.max_reserved_particles)
                    .ok_or(ParticleProjectionDiagnosticCode::BudgetExceeded)?;
                self.track_visual(&descriptor.visual);
                self.active.insert(*handle, descriptor.clone());
                self.reserved_particles = reserved;
                perceived
            }
            ParticleProjectionOp::Update { handle, patch } => {
                let current = self
                    .active
                    .get(handle)
                    .cloned()
                    .ok_or(ParticleProjectionDiagnosticCode::UnknownHandle)?;
                if patch.visual.is_some() && patch.sprite.is_some() {
                    return Err(ParticleProjectionDiagnosticCode::InvalidDescriptor);
                }
                let updated = apply_patch(current.clone(), patch);
                let perceived = self.validate_descriptor(assets, &updated)?;
                let reserved = (self.reserved_particles - current.max_particles)
                    .checked_add(updated.max_particles)
                    .filter(|reserved| *reserved <= self.limits.max_reserved_particles)
                    .ok_or(ParticleProjectionDiagnosticCode::BudgetExceeded)?;
                self.track_visual(&updated.visual);
                self.active.insert(*handle, updated);
                self.reserved_particles = reserved;
                perceived
            }
            ParticleProjectionOp::Destroy { handle } => {
                let removed = self
                    .active
                    .remove(handle)
                    .ok_or(ParticleProjectionDiagnosticCode::UnknownHandle)?;
                self.reserved_particles -= removed.max_particles;
                None
            }
            ParticleProjectionOp::SetPlaces { list, places } => {
                if !places.iter().all(place_is_finite) {
                    return Err(ParticleProjectionDiagnosticCode::InvalidDescriptor);
                }
                if places.is_empty() {
                    self.places.remove(list);
                } else {
                    self.places.insert(*list, places.clone());
                }
                None
            }
            ParticleProjectionOp::Shift { .. } => None,
        };
        Ok(perceived)
    }

    /// Checks an emitter. Refused: a colour curve key whose colour or age is
    /// not finite, as each particle's colour is blended from them (a NaN age
    /// blends NaN) into the shaded colour, which persists in temporal
    /// history and auto exposure; any other value that is not finite, which
    /// reaches the frame diffs a scene snapshot cannot read back; a sprite
    /// the assets lack, or of another kind. Anything else it perceived is
    /// named and drawn as given: the simulation (render-wgpu `particles.rs`)
    /// takes any finite value. A negative rate spawns nothing, a lifetime
    /// not positive dies at once, a velocity range draws in either order, a
    /// burst over its maximum is cut to it, a curve is read pair by pair
    /// whatever its shape (the renderer clamps its blend between keys), and
    /// collision values out of range bounce or slide as they say. A sprite's identity and
    /// frame count are the Engine's (a count of 0 draws one frame), and a
    /// cube draws no flipbook.
    fn validate_descriptor(
        &self,
        assets: &impl PresentationAssetLookup,
        descriptor: &ParticleEmitterDescriptor,
    ) -> Result<Option<&'static str>, ParticleProjectionDiagnosticCode> {
        if !descriptor
            .color_curve
            .iter()
            .all(|key| key.age.is_finite() && key.color.iter().all(|value| value.is_finite()))
            || !descriptor_is_finite(descriptor)
        {
            return Err(ParticleProjectionDiagnosticCode::InvalidDescriptor);
        }
        let mut flipbook = true;
        if let ParticleVisual::Billboard { sprite } = &descriptor.visual {
            // Packaged C# graphics admits image bytes as Texture. The
            // descriptor supplies frame layout; keep that resource's real
            // identity rather than inventing a sprite alias.
            let kind = if assets.presentation_asset_kind(&sprite.asset)
                == Some(RenderAssetKind::Texture)
            {
                RenderAssetKind::Texture
            } else if sprite.frame_count <= 1 {
                RenderAssetKind::Sprite
            } else {
                RenderAssetKind::SpriteAtlas
            };
            verify_asset(assets, &sprite.asset, kind).map_err(asset_diagnostic)?;
            flipbook = sprite.frame_count <= 1
                || descriptor.motion.any_frame
                || descriptor.flipbook_frames_per_second > 0.0;
        }
        let perceived = [
            (
                at_least(descriptor.rate_per_second, 0.0),
                "a negative rate",
            ),
            (descriptor.max_particles > 0, "a maximum of 0 particles"),
            (
                descriptor.burst_count <= descriptor.max_particles,
                "a burst over the maximum particles",
            ),
            (
                ordered_positive_range(descriptor.lifetime_seconds),
                "a lifetime range that is not positive and ordered",
            ),
            (
                ordered_vec3(descriptor.velocity_min, descriptor.velocity_max),
                "a velocity range out of order",
            ),
            (
                at_least(descriptor.flipbook_frames_per_second, 0.0) && flipbook,
                "a flipbook rate that is not positive",
            ),
            (
                validate_scalar_curve(&descriptor.size_curve),
                "a size curve not from age 0 to 1 in order, or a negative size",
            ),
            (
                validate_color_curve(&descriptor.color_curve),
                "a colour curve not from age 0 to 1 in order, or a negative channel or an alpha outside 0 to 1",
            ),
            (
                validate_collision(descriptor.collision.as_ref()),
                "collision values outside their ranges",
            ),
            (
                descriptor.motion.in_range(),
                "motion values outside their ranges",
            ),
        ]
        .into_iter()
        .find_map(|(valid, perceived)| (!valid).then_some(perceived));
        Ok(perceived)
    }

    fn track_visual(&mut self, visual: &ParticleVisual) {
        if let ParticleVisual::Billboard { sprite } = visual {
            self.referenced_sprites.insert(sprite.asset.clone());
        }
    }
}

fn apply_patch(
    mut descriptor: ParticleEmitterDescriptor,
    patch: &ParticleEmitterPatch,
) -> ParticleEmitterDescriptor {
    if let Some(value) = &patch.anchor {
        descriptor.anchor = value.clone();
    }
    if let Some(value) = &patch.visual {
        descriptor.visual = value.clone();
    }
    if let Some(value) = &patch.sprite {
        descriptor.visual = ParticleVisual::Billboard {
            sprite: value.clone(),
        };
    }
    if let Some(value) = patch.size_mode {
        descriptor.size_mode = value;
    }
    if let Some(value) = patch.blend {
        descriptor.blend = value;
    }
    if let Some(value) = patch.softness_metres {
        descriptor.softness_metres = value;
    }
    if let Some(value) = patch.lit {
        descriptor.lit = value;
    }
    if let Some(value) = patch.rate_per_second {
        descriptor.rate_per_second = value;
    }
    if let Some(value) = patch.burst_count {
        descriptor.burst_count = value;
    }
    if let Some(value) = patch.lifetime_seconds {
        descriptor.lifetime_seconds = value;
    }
    if let Some(value) = patch.velocity_min {
        descriptor.velocity_min = value;
    }
    if let Some(value) = patch.velocity_max {
        descriptor.velocity_max = value;
    }
    if let Some(value) = patch.acceleration {
        descriptor.acceleration = value;
    }
    if let Some(value) = &patch.size_curve {
        descriptor.size_curve.clone_from(value);
    }
    if let Some(value) = &patch.color_curve {
        descriptor.color_curve.clone_from(value);
    }
    if let Some(value) = patch.flipbook_frames_per_second {
        descriptor.flipbook_frames_per_second = value;
    }
    if let Some(value) = patch.max_particles {
        descriptor.max_particles = value;
    }
    if let Some(value) = patch.visible {
        descriptor.visible = value;
    }
    if let Some(value) = &patch.collision {
        descriptor.collision.clone_from(value);
    }
    if let Some(value) = patch.motion {
        descriptor.motion = value;
    }
    descriptor
}

fn deserialize_present_nullable<'de, D, T>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

/// Every value of an emitter but its colour curve finite.
fn descriptor_is_finite(descriptor: &ParticleEmitterDescriptor) -> bool {
    let scalars = [
        descriptor.softness_metres,
        descriptor.rate_per_second,
        descriptor.flipbook_frames_per_second,
    ]
    .into_iter()
    .chain(descriptor.lifetime_seconds)
    .chain(descriptor.velocity_min)
    .chain(descriptor.velocity_max)
    .chain(descriptor.acceleration)
    .chain(descriptor.motion.values())
    .chain(
        descriptor
            .size_curve
            .iter()
            .flat_map(|key| [key.age, key.value]),
    );
    let collision = descriptor.collision.iter().flat_map(|collision| {
        [
            collision.radius,
            collision.restitution,
            collision.friction,
            collision.sleep_speed,
        ]
        .into_iter()
        .chain(collision.volumes.iter().flat_map(|volume| match volume {
            ParticleCollisionVolume::Plane { normal, offset } => {
                normal.iter().copied().chain([*offset]).collect::<Vec<_>>()
            }
            ParticleCollisionVolume::Aabb { minimum, maximum } => {
                minimum.iter().chain(maximum).copied().collect()
            }
        }))
    });
    anchor_is_finite(&descriptor.anchor) && scalars.chain(collision).all(f32::is_finite)
}

fn validate_collision(collision: Option<&ParticleCollisionDescriptor>) -> bool {
    let Some(collision) = collision else {
        return true;
    };
    at_least(collision.radius, 0.0)
        && in_range(collision.restitution, 0.0, 1.0)
        && in_range(collision.friction, 0.0, 1.0)
        && (1..=32).contains(&collision.maximum_impacts)
        && at_least(collision.sleep_speed, 0.0)
        && (usize::from(!collision.world)..=16).contains(&collision.volumes.len())
        && collision.volumes.iter().all(validate_collision_volume)
}

fn validate_collision_volume(volume: &ParticleCollisionVolume) -> bool {
    match volume {
        ParticleCollisionVolume::Plane { normal, offset } => {
            let length_squared = normal.iter().map(|value| value * value).sum::<f32>();
            finite_vec3(*normal) && offset.is_finite() && (0.999..=1.001).contains(&length_squared)
        }
        ParticleCollisionVolume::Aabb { minimum, maximum } => {
            finite_vec3(*minimum)
                && finite_vec3(*maximum)
                && minimum.iter().zip(maximum).all(|(low, high)| low < high)
        }
    }
}

fn validate_scalar_curve(keys: &[ParticleScalarKey]) -> bool {
    curve_ages(keys.iter().map(|key| key.age))
        && keys
            .iter()
            .all(|key| key.value.is_finite() && key.value >= 0.0)
}

fn validate_color_curve(keys: &[ParticleColorKey]) -> bool {
    curve_ages(keys.iter().map(|key| key.age))
        && keys.iter().all(|key| {
            // Colour channels have no upper bound (an HDR glow); alpha
            // stays a share, as blending takes `1 - alpha`.
            let [red, green, blue, alpha] = key.color;
            [red, green, blue]
                .into_iter()
                .all(|value| at_least(value, 0.0))
                && in_range(alpha, 0.0, 1.0)
        })
}

fn curve_ages(ages: impl Iterator<Item = f32>) -> bool {
    let values = ages.collect::<Vec<_>>();
    values.len() >= 2
        && values.first() == Some(&0.0)
        && values.last() == Some(&1.0)
        && values
            .windows(2)
            .all(|pair| pair[0].is_finite() && pair[0] < pair[1])
}

fn anchor_is_finite(anchor: &ParticleAnchor) -> bool {
    match anchor {
        ParticleAnchor::World { position }
        | ParticleAnchor::EntityAttached {
            offset: position, ..
        }
        | ParticleAnchor::Places {
            offset: position, ..
        } => finite_vec3(*position),
    }
}

fn place_is_finite(place: &ParticlePlace) -> bool {
    let [x, z] = place.wind;
    finite_vec3(place.position)
        && [place.half_width, place.weight, place.scale, x, z]
            .into_iter()
            .all(f32::is_finite)
}

fn finite_vec3(value: [f32; 3]) -> bool {
    value.into_iter().all(f32::is_finite)
}

fn ordered_vec3(minimum: [f32; 3], maximum: [f32; 3]) -> bool {
    finite_vec3(minimum)
        && finite_vec3(maximum)
        && minimum
            .into_iter()
            .zip(maximum)
            .all(|(low, high)| low <= high)
}

/// A finite, positive, ordered `[min, max]` range.
fn ordered_positive_range(value: [f32; 2]) -> bool {
    value[0].is_finite() && value[1].is_finite() && value[0] > 0.0 && value[0] <= value[1]
}

fn at_least(value: f32, minimum: f32) -> bool {
    value.is_finite() && value >= minimum
}

fn in_range(value: f32, minimum: f32, maximum: f32) -> bool {
    value.is_finite() && (minimum..=maximum).contains(&value)
}

fn asset_diagnostic(error: PresentationAssetError) -> ParticleProjectionDiagnosticCode {
    match error {
        PresentationAssetError::Missing => ParticleProjectionDiagnosticCode::AssetMissing,
        PresentationAssetError::WrongKind => ParticleProjectionDiagnosticCode::AssetKindMismatch,
    }
}

fn operation_handle(op: &ParticleProjectionOp) -> Option<ParticleEmitterHandle> {
    match op {
        ParticleProjectionOp::Emit { .. }
        | ParticleProjectionOp::SetPlaces { .. }
        | ParticleProjectionOp::Shift { .. } => None,
        ParticleProjectionOp::Create { handle, .. }
        | ParticleProjectionOp::Update { handle, .. }
        | ParticleProjectionOp::Destroy { handle } => Some(*handle),
    }
}

const fn diagnostic_message(code: ParticleProjectionDiagnosticCode) -> &'static str {
    match code {
        ParticleProjectionDiagnosticCode::InvalidDescriptor => "particle descriptor is invalid",
        ParticleProjectionDiagnosticCode::AssetMissing => "particle sprite is unavailable",
        ParticleProjectionDiagnosticCode::AssetKindMismatch => {
            "particle sprite kind does not match its frame count"
        }
        ParticleProjectionDiagnosticCode::DuplicateSignal => {
            "particle burst signal was already projected"
        }
        ParticleProjectionDiagnosticCode::UnknownHandle => "particle emitter handle is not active",
        ParticleProjectionDiagnosticCode::AnchorMissing => "particle entity anchor is unavailable",
        ParticleProjectionDiagnosticCode::BudgetExceeded => {
            "particle projection budget is exhausted"
        }
        ParticleProjectionDiagnosticCode::UnavailableHost => "particle host is unavailable",
        ParticleProjectionDiagnosticCode::SpriteLoadFailed => "particle sprite failed to load",
        ParticleProjectionDiagnosticCode::HostFailure => "particle host operation failed",
    }
}
