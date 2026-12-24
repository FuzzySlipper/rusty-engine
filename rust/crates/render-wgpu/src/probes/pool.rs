//! The volume's texture: a slot for each brick, and which brick has which.
//!
//! One RGBA16F 3D texture. A slot is `SLOT` probes a side, the brick's own
//! and the first of the bricks beside it, so that a trilinear sample stays in
//! one slot, and its slabs follow each other along the depth. The first
//! `LAYERS` layers hold the slot of every brick of the volume's window, which
//! wraps, four to a texel: `lighting.wgsl` `probe_slot` reads it.

use glam::{IVec3, UVec3};

use super::bake::{half_bits, SIDE};
use super::volume::{Volume, WINDOW};
use crate::Gpu;

/// Texels along a slot's side.
pub(super) const SLOT: u32 = SIDE as u32 + 1;
/// Slots along each side of a layer of them.
const SLOTS: u32 = 8;
/// Layers of texels that say where the bricks are.
const LAYERS: u32 = WINDOW.y as u32 / 4;
/// Texels a row of them holds: four rows of the window's bricks.
const ROW: usize = WINDOW.x as usize;
/// `probe_texels.wgsl`'s workgroup.
const WORKGROUP: u32 = 64;

pub(super) struct Pool {
    texture: wgpu::Texture,
    pub view: wgpu::TextureView,
    /// Layers of slots there is texture for.
    layers: u32,
    /// Whether it holds a volume, and the slots' slabs with it.
    compact: bool,
    /// What the first layers hold.
    slots: Vec<[u16; 4]>,
    /// Writes its texels: made with the first volume.
    pub kernel: Option<wgpu::ComputePipeline>,
}

/// A texel to write, as `probe_texels.wgsl` takes it: its place in its block,
/// over that the block's number, and its four halves.
pub(super) type Texel = [u32; 3];

/// A texel of a block at `place`, which lies in a slot.
pub(super) fn texel(block: u32, place: UVec3, halves: &[u16; 4]) -> Texel {
    let two = |at: usize| u32::from(halves[at]) | u32::from(halves[at + 1]) << 16;
    let place = place.x | place.y << 4 | place.z << 8;
    [place | block << 14, two(0), two(2)]
}

/// A place in the texture, where a block begins.
fn placed(place: UVec3) -> u32 {
    place.x | place.y << 10 | place.z << 20
}

/// No place in the texture: what is written there goes nowhere.
const NOWHERE: u32 = u32::MAX;

pub(super) fn kernel(gpu: &Gpu, module: &wgpu::ShaderModule) -> wgpu::ComputePipeline {
    (gpu.device).create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some("render-wgpu probe texels"),
        layout: None,
        module,
        entry_point: Some("cs_place"),
        compilation_options: Default::default(),
        cache: None,
    })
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
            kernel: None,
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
            let kernel = self.kernel.take();
            *self = Self::new(gpu, self.compact);
            self.kernel = kernel;
        }
        had
    }

    /// Write the texels of blocks, each into the slot that `slots` gives its
    /// brick, if there is one; answers their bytes.
    pub fn upload(
        &self,
        gpu: &Gpu,
        texels: &[Texel],
        slots: impl Iterator<Item = Option<u32>>,
    ) -> u64 {
        let first = |slot: u32| {
            let at = UVec3::new(slot % SLOTS, slot / SLOTS % SLOTS, slot / (SLOTS * SLOTS));
            let place = at * SLOT * UVec3::new(1, 1, slabs(self.compact));
            placed(place + LAYERS * UVec3::Z)
        };
        let firsts: Vec<u32> = slots.map(|slot| slot.map_or(NOWHERE, first)).collect();
        self.write(gpu, texels, &firsts)
    }

    /// Write the texels of blocks that begin at `firsts`, wherever they are in
    /// one dispatch: a copy for each small run of them took most of a frame's
    /// preparation. Answers their bytes.
    fn write(&self, gpu: &Gpu, texels: &[Texel], firsts: &[u32]) -> u64 {
        let Some(kernel) = self.kernel.as_ref().filter(|_| !texels.is_empty()) else {
            return 0;
        };
        // Not mapped as it is made: it would be filled with zeros first.
        let buffer = |contents: &[u8]| {
            let buffer = gpu.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("render-wgpu probe texels"),
                size: contents.len() as u64,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            gpu.queue.write_buffer(&buffer, 0, contents);
            buffer
        };
        let words = buffer(bytemuck::cast_slice(texels));
        let firsts = buffer(bytemuck::cast_slice(firsts));
        let group = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("render-wgpu probe texels"),
            layout: &kernel.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&self.view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: words.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: firsts.as_entire_binding(),
                },
            ],
        });
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        let mut pass = encoder.begin_compute_pass(&Default::default());
        pass.set_pipeline(kernel);
        pass.set_bind_group(0, &group, &[]);
        pass.dispatch_workgroups((texels.len() as u32).div_ceil(WORKGROUP), 1, 1);
        drop(pass);
        gpu.queue.submit([encoder.finish()]);
        texels.len() as u64 * 8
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
        let deep = WINDOW.z as usize;
        let place = |index: usize| [index % ROW, index / ROW % deep, index / ROW / deep];
        // Each is a block of its own.
        let (texels, firsts): (Vec<_>, Vec<_>) = (0..)
            .zip(&texels)
            .map(|(block, &index)| {
                let place = UVec3::from_array(place(index).map(|at| at as u32));
                let texel = texel(block, UVec3::ZERO, &self.slots[index]);
                (texel, placed(place))
            })
            .unzip();
        self.write(gpu, &texels, &firsts)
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
            | wgpu::TextureUsages::STORAGE_BINDING
            | wgpu::TextureUsages::COPY_DST
            | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = texture.create_view(&Default::default());
    (texture, view)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shaders::{Entry, Features, Shaders};

    /// Every half, written into blocks across the texture, is in its place as
    /// it was: a brick's slot is read from one.
    #[test]
    fn a_texel_lands_in_its_place_to_the_bit() {
        let gpu = Gpu::headless_with_ray_queries().expect("a wgpu adapter");
        let module = Shaders::new().module(&gpu.device, Entry::ProbeTexels, Features::default());
        let mut pool = Pool::new(&gpu, false);
        pool.kernel = Some(kernel(&gpu, &module.expect("it composes")));
        pool.grow(&gpu, 1);
        let side = SLOTS * SLOT;
        let written: Vec<[u16; 4]> = (0..1 << 14)
            .map(|index: u16| [0, 1, 2, 3].map(|at| index * 4 + at))
            .collect();
        // A block for each slot, which begins behind the first layers and
        // has texels in some of its own.
        let (behind, apart) = (3, 10);
        let texels = (0..).zip(&written).map(|(index, halves)| {
            let (x, y) = (index % side, index / side % side);
            let place = UVec3::new(x % SLOT, y % SLOT, index / (side * side) * apart);
            texel(y / SLOT * SLOTS + x / SLOT, place, halves)
        });
        let mut firsts: Vec<u32> = (0..SLOTS * SLOTS)
            .map(|block| UVec3::new(block % SLOTS * SLOT, block / SLOTS * SLOT, behind))
            .map(placed)
            .collect();
        // One more whose brick has gone.
        let gone = texel(firsts.len() as u32, UVec3::ZERO, &[half_bits(1.0); 4]);
        firsts.push(NOWHERE);
        pool.write(&gpu, &texels.chain([gone]).collect::<Vec<_>>(), &firsts);

        let layers = (written.len() as u32).div_ceil(side * side);
        let row = (side * 8).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let buffer = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: u64::from(row * side * layers),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        for layer in 0..layers {
            encoder.copy_texture_to_buffer(
                wgpu::TexelCopyTextureInfo {
                    origin: wgpu::Origin3d {
                        x: 0,
                        y: 0,
                        z: behind + layer * apart,
                    },
                    ..pool.texture.as_image_copy()
                },
                wgpu::TexelCopyBufferInfo {
                    buffer: &buffer,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset: u64::from(row * side * layer),
                        bytes_per_row: Some(row),
                        rows_per_image: Some(side),
                    },
                },
                wgpu::Extent3d {
                    width: side,
                    height: side,
                    depth_or_array_layers: 1,
                },
            );
        }
        gpu.queue.submit([encoder.finish()]);
        buffer.slice(..).map_async(wgpu::MapMode::Read, |_| {});
        assert!(gpu.wait());
        let mapped = buffer.slice(..).get_mapped_range().expect("mapped");
        let read = mapped.chunks(row as usize).flat_map(|row| {
            let halves: &[u16] = bytemuck::cast_slice(&row[..side as usize * 8]);
            halves.as_chunks::<4>().0
        });
        for (was, is) in written.as_flattened().iter().zip(read.flatten()) {
            let same = match was >> 10 & 31 {
                // Infinite, or not a number.
                31 => true,
                // Too small to be normal.
                0 => is == was || is & 0x7fff == 0,
                _ => is == was,
            };
            assert!(same, "{was:#x} as {is:#x}");
        }
    }
}
