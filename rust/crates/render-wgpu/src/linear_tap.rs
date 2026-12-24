//! A frame's linear light, read back for tools: the HDR picture its finish
//! pass reads, before the analytic fog, bloom, exposure and tone mapping, and
//! with the volumetric fog. Under Ray
//! Reconstruction that is its result, at the output's size; otherwise what
//! the world drew at render size, jittered under a temporal stage. The
//! background is not in it: it draws into the output.

use half::f16;

use crate::frame::PixelRect;
use crate::{Gpu, Renderer};

/// Bytes a texel of `finish::HDR_FORMAT` holds.
const TEXEL_BYTES: u32 = 8;

/// A picture, top to bottom: light times the share of the pixel the world
/// covers, and that share.
#[derive(Debug, Clone)]
pub struct LinearPicture {
    pub width: u32,
    pub height: u32,
    pub light: Vec<[f32; 4]>,
}

/// The last frame's copy, once one drew.
#[derive(Default)]
pub(crate) struct LinearTap {
    copied: Option<(wgpu::Buffer, (u32, u32))>,
}

fn row_bytes(width: u32) -> u32 {
    (width * TEXEL_BYTES).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT)
}

impl LinearTap {
    /// Copy `texture`, the view's own `area` of it.
    pub fn encode(
        &mut self,
        gpu: &Gpu,
        encoder: &mut wgpu::CommandEncoder,
        texture: &wgpu::Texture,
        area: PixelRect,
    ) {
        let size = (area.width, area.height);
        let bytes_per_row = row_bytes(size.0);
        if self.copied.as_ref().is_none_or(|(_, held)| *held != size) {
            let buffer = gpu.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("render-wgpu linear picture"),
                size: u64::from(bytes_per_row) * u64::from(size.1),
                usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            self.copied = Some((buffer, size));
        }
        let (buffer, _) = self.copied.as_ref().expect("made above");
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: area.x,
                    y: area.y,
                    z: 0,
                },
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(bytes_per_row),
                    rows_per_image: None,
                },
            },
            crate::target::extent(size.0, size.1),
        );
    }
}

impl Renderer {
    /// Keep each output frame's first world view's linear light for
    /// [`Self::linear_picture`]: for tools and tests.
    #[doc(hidden)]
    pub fn set_linear_tap(&mut self, wanted: bool) {
        self.linear_tap = wanted.then(LinearTap::default);
        self.finish.set_read_back(wanted);
    }

    /// The last output frame's linear light, waiting for the device; `None`
    /// before one drew with the tap set.
    #[doc(hidden)]
    pub fn linear_picture(&self) -> Option<LinearPicture> {
        let (buffer, (width, height)) = self.linear_tap.as_ref()?.copied.as_ref()?;
        let slice = buffer.slice(..);
        slice.map_async(wgpu::MapMode::Read, |_| {});
        self.gpu.wait();
        let mapped = slice.get_mapped_range().ok()?;
        let light = mapped
            .chunks_exact(row_bytes(*width) as usize)
            .flat_map(|row| {
                row[..(*width * TEXEL_BYTES) as usize]
                    .as_chunks::<8>()
                    .0
                    .iter()
                    .map(|texel| {
                        std::array::from_fn(|channel| {
                            let at = 2 * channel;
                            f16::from_le_bytes([texel[at], texel[at + 1]]).to_f32()
                        })
                    })
            })
            .collect();
        drop(mapped);
        buffer.unmap();
        Some(LinearPicture {
            width: *width,
            height: *height,
            light,
        })
    }
}
