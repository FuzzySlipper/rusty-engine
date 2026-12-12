//! Sprite batches: one retained node draws many camera-facing sprites from one
//! atlas.
//!
//! A batch is static scatter such as vegetation billboards or a crowd far off:
//! each instance has its own position in the batch node's space, scale and
//! atlas frame, and the batch is created, shown and released as one node. The
//! instances are rows of the node, not nodes: they are never picked, moved or
//! animated one by one.

use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::SpriteInstanceDescriptor;

/// The most instances one batch is meant to hold; more are drawn and
/// warned of.
pub const MAX_SPRITE_BATCH_INSTANCES: usize = 65_536;

/// The most instances one batch can hold: the renderer keeps a batch's rows,
/// 48 bytes each, in one vertex buffer, and 256 MiB is the smallest buffer
/// size limit a device grants (wgpu's default `max_buffer_size`). A larger
/// buffer is a wgpu validation error, which the renderer panics on.
pub const SPRITE_BATCH_INSTANCE_LIMIT: usize = (256 << 20) / 48;

/// One sprite of a batch, in the batch node's space.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SpriteBatchInstance {
    pub position: [f32; 3],
    /// Multiplies the frame's size; positive.
    pub scale: f32,
    pub frame: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SpriteBatchDescriptor {
    /// What every instance shares: atlas, pivot, the size of a frame with no
    /// size of its own, billboard, tint, render order, depth, layer, shading
    /// and material, and the batch node's transform, visibility and
    /// metadata. Its `frame` is not used: each instance names its own. Sizes
    /// are in world units, and a batch is not placed in the viewport or
    /// attached.
    pub sprite: SpriteInstanceDescriptor,
    /// Shared, so copies of the batch do not copy its instances.
    pub instances: Arc<[SpriteBatchInstance]>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum SpriteBatchError {
    TooManyInstances { instances: usize, limit: usize },
    InvalidInstance { index: usize },
}

impl SpriteBatchDescriptor {
    /// Checks a batch's instances; its shared sprite is checked where it is
    /// made. Refused: more than [`SPRITE_BATCH_INSTANCE_LIMIT`] instances,
    /// and an instance whose position or scale is not finite, which reaches
    /// the frame diffs a scene snapshot cannot read back. Perceived, drawn
    /// as given: more than [`MAX_SPRITE_BATCH_INSTANCES`], and a scale not
    /// positive (a degenerate quad).
    pub fn validate(&self) -> Result<Option<SpriteBatchError>, SpriteBatchError> {
        let instances = self.instances.len();
        if instances > SPRITE_BATCH_INSTANCE_LIMIT {
            return Err(SpriteBatchError::TooManyInstances {
                instances,
                limit: SPRITE_BATCH_INSTANCE_LIMIT,
            });
        }
        if let Some(index) = self.instances.iter().position(|instance| {
            !(instance.position.iter().all(|value| value.is_finite()) && instance.scale.is_finite())
        }) {
            return Err(SpriteBatchError::InvalidInstance { index });
        }
        if instances > MAX_SPRITE_BATCH_INSTANCES {
            return Ok(Some(SpriteBatchError::TooManyInstances {
                instances,
                limit: MAX_SPRITE_BATCH_INSTANCES,
            }));
        }
        Ok(self
            .instances
            .iter()
            .position(|instance| instance.scale <= 0.0)
            .map(|index| SpriteBatchError::InvalidInstance { index }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        BillboardMode, RenderLayer, RenderMetadata, SpriteAttachment, SpriteDepthPolicy,
        SpriteMaterialDescriptor, SpriteShading, SpriteSizeMode, Transform,
    };

    fn batch(instances: Vec<SpriteBatchInstance>) -> SpriteBatchDescriptor {
        SpriteBatchDescriptor {
            sprite: SpriteInstanceDescriptor {
                asset: "atlas".to_string(),
                frame: 0,
                pivot: [0.5, 0.5],
                size: [1.0, 1.0],
                size_mode: SpriteSizeMode::World,
                billboard: BillboardMode::Spherical,
                tint: [1.0; 4],
                render_order: 0,
                depth: SpriteDepthPolicy::Default,
                layer: RenderLayer::Scene,
                viewport_placement: None,
                shading: SpriteShading::Unlit,
                material: SpriteMaterialDescriptor::default(),
                visible: true,
                transform: Transform::IDENTITY,
                attachment: SpriteAttachment::default(),
                metadata: RenderMetadata::default(),
            },
            instances: instances.into(),
        }
    }

    const ONE: SpriteBatchInstance = SpriteBatchInstance {
        position: [0.0; 3],
        scale: 1.0,
        frame: 0,
    };

    #[test]
    fn an_oversized_batch_is_drawn_with_a_warning_but_never_with_a_non_finite_instance() {
        let oversized = MAX_SPRITE_BATCH_INSTANCES + 1;
        assert_eq!(
            batch(vec![ONE; oversized]).validate(),
            Ok(Some(SpriteBatchError::TooManyInstances {
                instances: oversized,
                limit: MAX_SPRITE_BATCH_INSTANCES,
            }))
        );

        let last = oversized - 1;
        for broken in [
            SpriteBatchInstance {
                position: [0.0, f32::NAN, 0.0],
                ..ONE
            },
            SpriteBatchInstance {
                scale: f32::INFINITY,
                ..ONE
            },
        ] {
            let mut instances = vec![ONE; oversized];
            instances[last] = broken;
            assert_eq!(
                batch(instances).validate(),
                Err(SpriteBatchError::InvalidInstance { index: last })
            );
        }
    }
}
