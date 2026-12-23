//! The volume's texture: a slot for each brick, and which brick has which.
//!
//! One RGBA16F 3D texture. A slot is `SLOT` probes a side, the brick's own
//! and the first of the bricks beside it, so that a trilinear sample stays in
//! one slot, and its slabs follow each other along the depth. The first
//! `LAYERS` layers hold the slot of every brick of the volume's window, which
//! wraps, four to a texel: `lighting.wgsl` `probe_slot` reads it.

use glam::IVec3;

use super::bake::{half_bits, Block, SIDE};
use super::volume::{Volume, WINDOW};
use crate::Gpu;

/// Texels along a slot's side.
const SLOT: u32 = SIDE as u32 + 1;
/// Slots along each side of a layer of them.
const SLOTS: u32 = 8;
/// Layers of texels that say where the bricks are.
const LAYERS: u32 = WINDOW.y as u32 / 4;
/// Texels a row of them holds: four rows of the window's bricks.
const ROW: usize = WINDOW.x as usize;

pub(super) struct Pool {
    texture: wgpu::Texture,
    pub view: wgpu::TextureView,
    /// Layers of slots there is texture for.
    layers: u32,
    /// Whether it holds a volume, and the slots' slabs with it.
    compact: bool,
    /// What the first layers hold.
    slots: Vec<[u16; 4]>,
}

/// Texels a probe takes: one per colour channel and one for its cell's walls,
/// or in the compact encoding one, and one for its weight.
fn slabs(compact: bool) -> u32 {
    if compact {
        2
    } else {
        4
    }
}

impl Pool {
    pub fn new(gpu: &Gpu, compact: bool) -> Self {
        let (texture, view) = texture(gpu, [1; 3]);
        Self {
            texture,
            view,
            layers: 0,
            compact,
            slots: Vec::new(),
        }
    }

    pub fn bytes(&self) -> u64 {
        let size = self.texture.size();
        u64::from(size.width) * u64::from(size.height) * u64::from(size.depth_or_array_layers) * 8
    }

    /// Have room for `slots` slots, keeping what there is. Returns whether
    /// the texture is another now.
    pub fn grow(&mut self, gpu: &Gpu, slots: u32) -> bool {
        let layers = slots.div_ceil(SLOTS * SLOTS).next_power_of_two();
        if layers <= self.layers {
            return false;
        }
        let side = SLOTS * SLOT;
        let depth = |layers: u32| LAYERS + layers * SLOT * slabs(self.compact);
        let (texture, view) = texture(gpu, [side, side, depth(layers)]);
        if self.layers == 0 {
            // A new texture is all zero: no brick has a slot.
            self.slots = vec![[0; 4]; ROW * WINDOW.z as usize * LAYERS as usize];
        } else {
            let mut encoder = gpu.device.create_command_encoder(&Default::default());
            encoder.copy_texture_to_texture(
                self.texture.as_image_copy(),
                texture.as_image_copy(),
                wgpu::Extent3d {
                    width: side,
                    height: side,
                    depth_or_array_layers: depth(self.layers),
                },
            );
            gpu.queue.submit([encoder.finish()]);
        }
        self.texture = texture;
        self.view = view;
        self.layers = layers;
        true
    }

    /// Forget every brick, and the texture.
    pub fn clear(&mut self, gpu: &Gpu) -> bool {
        let had = self.layers > 0;
        if had {
            *self = Self::new(gpu, self.compact);
        }
        had
    }

    /// Write a block of a brick in `slot`; answers its bytes.
    pub fn upload(&self, gpu: &Gpu, slot: u32, block: &Block) -> u64 {
        let [low, high] = block.range.map(|at| at.as_uvec3());
        let size = high - low + 1;
        let slab = size.element_product() as usize * 4;
        for (at, texels) in (0..).zip(block.texels.chunks(slab)) {
            let origin = wgpu::Origin3d {
                x: slot % SLOTS * SLOT + low.x,
                y: slot / SLOTS % SLOTS * SLOT + low.y,
                z: LAYERS + slot / (SLOTS * SLOTS) * SLOT * slabs(self.compact) + at * SLOT + low.z,
            };
            self.write(gpu, origin, size.to_array(), bytemuck::cast_slice(texels));
        }
        size_of_val(&block.texels[..]) as u64
    }

    /// Say which slots the bricks of `volume` have that came or went, and
    /// that those around them have or miss a neighbour; answers its bytes.
    pub fn show(&mut self, gpu: &Gpu, volume: &mut Volume) -> u64 {
        let mut texels = std::collections::BTreeSet::new();
        let around = |brick: &IVec3| super::bake::cells([*brick - 1, *brick + 1]);
        let changed: std::collections::HashSet<IVec3> = volume
            .shown
            .drain()
            .flat_map(|brick| around(&brick))
            .collect();
        for brick in changed {
            let value = match volume.brick(brick) {
                Some(kept) if volume.is_shown(brick) => {
                    let whole = around(&brick).all(|beside| volume.is_shown(beside));
                    let slot = kept.slot as f32 + 1.0;
                    if whole {
                        slot
                    } else {
                        -slot
                    }
                }
                // Another brick has its place in a window that moved.
                _ if (brick - volume.window).cmplt(IVec3::ZERO).any()
                    || (brick - volume.window).cmpge(WINDOW).any() =>
                {
                    let place = brick & (WINDOW - 1);
                    let inside = volume.window + ((place - volume.window) & (WINDOW - 1));
                    if volume.is_shown(inside) {
                        continue;
                    }
                    0.0
                }
                _ => 0.0,
            };
            let at = brick & (WINDOW - 1);
            let index = ((at.y >> 2) as usize * WINDOW.z as usize + at.z as usize) * ROW
                + ((at.x >> 2) | ((at.y & 3) << 4)) as usize;
            let bits = half_bits(value);
            if std::mem::replace(&mut self.slots[index][(at.x & 3) as usize], bits) != bits {
                texels.insert(index);
            }
        }
        for index in &texels {
            let origin = wgpu::Origin3d {
                x: (index % ROW) as u32,
                y: (index / ROW % WINDOW.z as usize) as u32,
                z: (index / ROW / WINDOW.z as usize) as u32,
            };
            let texel = bytemuck::bytes_of(&self.slots[*index]);
            self.write(gpu, origin, [1; 3], texel);
        }
        texels.len() as u64 * 8
    }

    fn write(&self, gpu: &Gpu, origin: wgpu::Origin3d, [x, y, z]: [u32; 3], bytes: &[u8]) {
        gpu.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                origin,
                ..self.texture.as_image_copy()
            },
            bytes,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(x * 8),
                rows_per_image: Some(y),
            },
            wgpu::Extent3d {
                width: x,
                height: y,
                depth_or_array_layers: z,
            },
        );
    }
}

fn texture(gpu: &Gpu, [width, height, depth]: [u32; 3]) -> (wgpu::Texture, wgpu::TextureView) {
    let texture = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("render-wgpu probes"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: depth,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D3,
        format: wgpu::TextureFormat::Rgba16Float,
        usage: wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_DST
            | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = texture.create_view(&Default::default());
    (texture, view)
}
