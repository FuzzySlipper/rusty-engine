use serde::{Deserialize, Serialize};

use crate::{
    AudioProjectionOp, BillboardProjectionOp, DebrisProjectionOp, ParticleProjectionOp,
    VideoProjectionOp,
};

pub const PRESENTATION_FRAME_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PresentationOpMeta {
    pub sequence: u32,
}

impl PresentationOpMeta {
    pub const fn new(sequence: u32) -> Self {
        Self { sequence }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
// Written as `{"audio": {..}}`, with no serde `tag`: what a tagged enum holds
// is read into a buffer first, which costs a browser's modules code and time.
pub enum PresentationOp {
    Audio {
        meta: PresentationOpMeta,
        op: AudioProjectionOp,
    },
    Billboard {
        meta: PresentationOpMeta,
        op: BillboardProjectionOp,
    },
    Debris {
        meta: PresentationOpMeta,
        op: DebrisProjectionOp,
    },
    Particle {
        meta: PresentationOpMeta,
        op: ParticleProjectionOp,
    },
    Video {
        meta: PresentationOpMeta,
        op: VideoProjectionOp,
    },
}

impl PresentationOp {
    pub const fn meta(&self) -> PresentationOpMeta {
        match self {
            Self::Audio { meta, .. }
            | Self::Billboard { meta, .. }
            | Self::Debris { meta, .. }
            | Self::Particle { meta, .. }
            | Self::Video { meta, .. } => *meta,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PresentationFrameDiff {
    pub schema_version: u32,
    pub ops: Vec<PresentationOp>,
}

impl Default for PresentationFrameDiff {
    fn default() -> Self {
        Self::new()
    }
}

impl PresentationFrameDiff {
    pub const fn new() -> Self {
        Self {
            schema_version: PRESENTATION_FRAME_SCHEMA_VERSION,
            ops: Vec::new(),
        }
    }

    pub fn from_ops(ops: Vec<PresentationOp>) -> Self {
        Self {
            schema_version: PRESENTATION_FRAME_SCHEMA_VERSION,
            ops,
        }
    }

    /// Transient events from the current operation, and all of its debris, may
    /// accompany its full baseline once. They are never copied into retained recovery state.
    pub fn transient_events(&self) -> Self {
        let mut ops = Vec::new();
        for op in &self.ops {
            let meta = PresentationOpMeta::new(ops.len() as u32);
            match op {
                PresentationOp::Audio {
                    op: op @ AudioProjectionOp::Emit { .. },
                    ..
                } => {
                    ops.push(PresentationOp::Audio {
                        meta,
                        op: op.clone(),
                    });
                }
                PresentationOp::Audio {
                    op: op @ AudioProjectionOp::Retire { .. },
                    ..
                } => {
                    ops.push(PresentationOp::Audio {
                        meta,
                        op: op.clone(),
                    });
                }
                PresentationOp::Particle {
                    op:
                        op @ (ParticleProjectionOp::Emit { .. } | ParticleProjectionOp::Shift { .. }),
                    ..
                } => {
                    ops.push(PresentationOp::Particle {
                        meta,
                        op: op.clone(),
                    });
                }
                PresentationOp::Debris { op, .. } => {
                    ops.push(PresentationOp::Debris {
                        meta,
                        op: op.clone(),
                    });
                }
                _ => {}
            }
        }
        Self { ops, ..Self::new() }
    }

    /// The entities this frame's labels and emitters are attached to, a
    /// one-shot burst's among them.
    pub fn followed_entities(&self) -> impl Iterator<Item = u64> + '_ {
        self.ops.iter().filter_map(|op| match op {
            PresentationOp::Billboard { op, .. } => match op {
                BillboardProjectionOp::Create { descriptor, .. } => descriptor.anchor.entity(),
                BillboardProjectionOp::Update { patch, .. } => patch.anchor.as_ref()?.entity(),
                BillboardProjectionOp::Destroy { .. } => None,
            },
            PresentationOp::Particle { op, .. } => match op {
                ParticleProjectionOp::Emit { descriptor, .. }
                | ParticleProjectionOp::Create { descriptor, .. } => descriptor.anchor.entity(),
                ParticleProjectionOp::Update { patch, .. } => patch.anchor.as_ref()?.entity(),
                ParticleProjectionOp::Destroy { .. }
                | ParticleProjectionOp::SetPlaces { .. }
                | ParticleProjectionOp::Shift { .. } => None,
            },
            _ => None,
        })
    }

    pub fn is_empty(&self) -> bool {
        self.ops.is_empty()
    }
}
