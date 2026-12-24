//! Each storm's own volume (`cloud_noise.wgsl` `cs_storm`): made once, when
//! its region is first placed, from the region's id, so a storm keeps its
//! shape for as long as it stands, wherever it goes and however it grows.

use std::collections::BTreeMap;

use glam::{Vec2, Vec3};
use render_model::{CloudRegionDescriptor, CloudsDescriptor};

use super::{bind, compute, volume, Sky};
use crate::frame::region_thickness;
use crate::Gpu;

/// A volume's cells (`cloudscape.wgsl` `STORM_CELLS`), and the volumes side
/// by side and one behind the other.
const CELLS: [u32; 3] = [96, 48, 96];
const ROW: u32 = 8;
/// How far past its height a storm's volume reaches (`STORM_TALL`).
pub(super) const TALL: f32 = 1.06;
/// A storm whose breadth over its height changed by more than this since it
/// was made is another storm.
const RESHAPED: f32 = 1.8;
/// The heights a storm's anvil starts to spread at and has spread by.
const ANVIL: [f32; 2] = [5_000.0, 12_000.0];

struct Made {
    slot: u32,
    /// Its breadth over its height when it was made.
    breadth: f32,
    /// The cosine and sine of its turn.
    turn: Vec2,
}

pub(super) struct Storms {
    pipeline: wgpu::ComputePipeline,
    layout: wgpu::BindGroupLayout,
    volumes: wgpu::TextureView,
    blank: wgpu::TextureView,
    made: BTreeMap<u32, Made>,
}

impl Storms {
    pub fn new(gpu: &Gpu, module: &wgpu::ShaderModule, layout: &wgpu::BindGroupLayout) -> Self {
        let rows = CloudRegionDescriptor::MAX_REGIONS as u32 / ROW;
        let size = [CELLS[0] * ROW, CELLS[1], CELLS[2] * rows];
        Self {
            pipeline: compute(&gpu.device, module, "cs_storm", &[Some(layout)]),
            layout: layout.clone(),
            volumes: volume(&gpu.device, "render-wgpu storms", size, 1)
                .create_view(&Default::default()),
            blank: volume(&gpu.device, "render-wgpu blank storm", [1; 3], 1)
                .create_view(&Default::default()),
            made: BTreeMap::new(),
        }
    }

    pub fn volumes(&self) -> &wgpu::TextureView {
        &self.volumes
    }

    /// Make the storms of `sky` that have none.
    pub fn place(&mut self, gpu: &Gpu, encoder: &mut wgpu::CommandEncoder, sky: &Sky) {
        use wgpu::util::DeviceExt as _;
        let storms: Vec<_> = (sky.regions.iter())
            .filter(|(_, region)| region.kind == render_model::CloudKind::Cumulonimbus)
            .map(|(id, region)| {
                let height = region_thickness(region, Some(sky.layer)).max(1.0);
                (*id, height, region.radius.abs() / height)
            })
            .collect();
        self.made.retain(|made, one| {
            storms.iter().any(|(id, _, breadth)| {
                let change = breadth / one.breadth;
                id == made && (1.0 / RESHAPED..=RESHAPED).contains(&change)
            })
        });
        for (id, height, breadth) in storms {
            if self.made.contains_key(&id) {
                continue;
            }
            let free = (0..CloudRegionDescriptor::MAX_REGIONS as u32)
                .find(|slot| self.made.values().all(|made| made.slot != *slot));
            let Some(slot) = free else { break };
            let turn = Vec2::from_angle(id as f32 * 2.399_963);
            // The wind as the storm's own frame sees it.
            let wind = Vec2::new(turn.x, -turn.y).rotate(sky.wind);
            let towers = (5.0 + 5.0 * breadth).clamp(6.0, 22.0).floor();
            let anvil = ((height - ANVIL[0]) / (ANVIL[1] - ANVIL[0])).clamp(0.0, 1.0);
            let params: [u32; 12] = [
                CELLS[0],
                CELLS[1],
                CELLS[2],
                slot,
                ((id.wrapping_mul(7919) & 0xffff) as f32).to_bits(),
                breadth.clamp(0.25, 6.0).to_bits(),
                anvil.to_bits(),
                towers.to_bits(),
                wind.x.to_bits(),
                wind.y.to_bits(),
                0,
                0,
            ];
            let params = (gpu.device).create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("render-wgpu storm"),
                contents: bytemuck::cast_slice(&params),
                usage: wgpu::BufferUsages::UNIFORM,
            });
            let view = wgpu::BindingResource::TextureView;
            let group = bind(
                &gpu.device,
                "render-wgpu storm",
                &self.layout,
                &[
                    (0, params.as_entire_binding()),
                    (1, view(&self.volumes)),
                    (2, view(&self.blank)),
                ],
            );
            let mut pass = encoder.begin_compute_pass(&Default::default());
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &group, &[]);
            pass.dispatch_workgroups(CELLS[0] / 4, CELLS[1] / 4, CELLS[2] / 4);
            drop(pass);
            self.made.insert(
                id,
                Made {
                    slot,
                    breadth,
                    turn,
                },
            );
        }
    }

    /// A storm's rows (`cloudscape.wgsl` `Storm`).
    pub fn row(
        &self,
        id: u32,
        region: &CloudRegionDescriptor,
        layer: &CloudsDescriptor,
        sky: &Sky,
    ) -> Option<[[f32; 4]; 4]> {
        let made = self.made.get(&id)?;
        let centre = super::centre(region, sky.time);
        let glow = Vec3::from(region.glow);
        Some([
            [centre.x, centre.y, region.radius.abs(), layer.altitude],
            [
                region_thickness(region, Some(*layer)),
                region.darkness,
                region.coverage,
                region.rain,
            ],
            [
                made.turn.x,
                made.turn.y,
                made.slot as f32,
                f32::from(u8::from(glow != Vec3::ZERO)),
            ],
            [glow.x, glow.y, glow.z, 0.0],
        ])
    }
}
