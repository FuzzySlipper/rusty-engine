//! The renderer's side of debris: its ops taken in, its looks bound to the
//! scene's materials, and its draws in a view.

use std::collections::BTreeMap;
use std::sync::Arc;

use glam::Vec3;
use render_model::{CubeFaceRun, CubeFacesPayload};
use render_presentation::{DebrisLook, DebrisProjectionOp};
use svc_cube_faces::{cell_faces, CubeShape, FACE_INDICES};

use super::{Card, Look, LookDraw};
use crate::batch::Pass;
use crate::frame::{caster_bind_group, frame_bind_groups, Encoded, FrameBindings, ViewLayer};
use crate::shaders::Features;
use crate::tables::PartClass;
use crate::Renderer;

/// One cell of a cube from 0 to 1, by the quarter turns of its cell.
fn cube(turns: u8) -> CubeFacesPayload {
    let faces = cell_faces(turns).to_vec();
    CubeFacesPayload {
        runs: vec![CubeFaceRun {
            faces: faces.len() as u32,
            tile_origin: [0.0; 3],
        }],
        faces: faces.into(),
        shape: CubeShape {
            base: [0; 3],
            cell_size: 1.0,
            tile_scale: 1.0,
            corner_light: None,
            brighter_diagonal: false,
        },
    }
}

impl Renderer {
    /// Take in a debris op.
    pub(crate) fn apply_debris(&mut self, op: &DebrisProjectionOp) -> Result<(), String> {
        let DebrisProjectionOp::Throw(throw) = op else {
            self.debris.apply(op);
            return Ok(());
        };
        self.ready_debris()?;
        let looks: Vec<_> = (throw.looks.iter())
            .map(|look| self.debris_look(look))
            .collect();
        self.debris.throw(throw, &looks);
        Ok(())
    }

    /// Make what debris is moved and drawn with, at the first there is, or
    /// say why this device has none.
    pub(crate) fn ready_debris(&mut self) -> Result<(), String> {
        if self.debris.card.is_some() {
            return Ok(());
        }
        // Its steps are the particles', and they meet the same scene.
        self.ready_particles()?;
        let mut cubes = Vec::new();
        for turns in 0..4 {
            let made = (self.cube_pages).mesh(&self.gpu, &self.terrain_pages, &cube(turns));
            cubes.push(made.ok_or("there is no room for its cubes' faces")?);
        }
        let cubes = cubes.try_into().ok().expect("four were made");
        self.debris.card = Some(Card::new(&self.gpu, self.debris.most, cubes));
        self.bind_debris();
        Ok(())
    }

    /// Bind what the frame's groups have, with the debris's rows for the
    /// parts'.
    pub(crate) fn bind_debris(&mut self) {
        let Some(card) = &self.debris.card else {
            return;
        };
        let [frame, ..] = frame_bind_groups(
            &self.gpu.device,
            &self.layouts,
            FrameBindings {
                parts: &card.parts,
                instances: &card.instances,
                previous: &card.previous,
                ..self.frame_bindings()
            },
        );
        let caster = caster_bind_group(
            &self.gpu.device,
            &self.layouts.casters,
            &self.frame_buffer,
            &card.parts,
            &card.instances,
            &self.shadows,
            self.scatter_copies.buffer(),
            [&self.terrain_pages.runs, &self.ground_marks.runs],
            self.cube_pages.buffer(),
        );
        if let Some(card) = &mut self.debris.card {
            (card.frame, card.caster) = (Some(frame), Some(caster));
        }
    }

    /// `look` with the scene's materials bound; none where it has none of
    /// them.
    pub(crate) fn debris_look(&mut self, look: &DebrisLook) -> Option<Arc<Look>> {
        self.debris
            .look_like(look)
            .or_else(|| self.bind_debris_look(look).map(Arc::new))
    }

    /// Debris that is there looks as `material` is defined now.
    pub(crate) fn rebind_debris(&mut self, material: &str) {
        for look in self.debris.looks_of(material) {
            if let Some(mut now) = self.bind_debris_look(&look.descriptor) {
                let made = &self.debris.drawable;
                now.before = (!now.drawable(made)).then(|| look.drawn(made).clone());
                self.debris.show_as(&look, &Arc::new(now));
            }
        }
    }

    fn bind_debris_look(&mut self, look: &DebrisLook) -> Option<Look> {
        let mut draws: Vec<LookDraw> = Vec::new();
        let mut shown = None;
        let mut last = None;
        for (face, name) in (0u32..).zip(&look.materials) {
            let Some(id) = self.tables.names.get(name) else {
                last = None;
                continue;
            };
            if let Some(draw) = draws.last_mut().filter(|_| last == Some(id)) {
                draw.faces.end = face + 1;
                continue;
            }
            let Some(row) = self.tables.materials.get(id).cloned() else {
                last = None;
                continue;
            };
            last = Some(id);
            let (color, emission) = crate::apply::instance_colors(&row.descriptor, None);
            // Nothing marks it, and it reads no copy of the scene, as what
            // reflects it does, and water.
            let own = (row.features | Features::CUBE_FACES)
                .without(
                    Features::SCREEN_REFLECTION
                        | Features::GLASS_REFRACTION
                        | Features::WATER
                        | Features::WATER_SCENE,
                )
                .without(Features::SOFT_GROUND | Features::WATER_BED)
                .without(Features::PRODUCT_DATA | Features::LAYER_WEIGHTS);
            let pass = Pass::of(
                PartClass {
                    blend: color[3] < 1.0 || crate::apply::blends(&row.descriptor),
                    double_sided: row.descriptor.double_sided,
                    lines: false,
                    shadow: false,
                    tinted_shadow: false,
                    closed_caster: false,
                    features: own,
                },
                false,
            );
            // Its corners are all open. What draws the voxels themselves
            // reads a light at each: the same pipelines draw both.
            let shaded = own | Features::VERTEX_OCCLUSION;
            let features = if self.debris_variant(own, pass) && !self.debris_variant(shaded, pass) {
                own
            } else {
                shaded
            };
            self.debris.wanted.insert((features, pass));
            shown.get_or_insert((color, emission));
            draws.push(LookDraw {
                material: row.bind_group().clone(),
                features,
                pass,
                faces: face..face + 1,
            });
        }
        let (color, emission) = shown?;
        Some(Look {
            descriptor: look.clone(),
            draws,
            color,
            emission,
            before: None,
        })
    }

    /// Whether everything that drawing `features` in `pass` needs is made.
    fn debris_variant(&self, features: Features, pass: Pass) -> bool {
        self.debris.drawable.contains(&(features, pass))
            || self
                .variant_work(features, &[pass], ViewLayer::World, false, |_| true)
                .is_none()
    }

    /// Have the looks that wait for their pipelines draw where those are
    /// made, and ask for the others'.
    pub(crate) fn ready_debris_looks(&mut self) {
        for (features, pass) in std::mem::take(&mut self.debris.wanted) {
            if self.debris.drawable.contains(&(features, pass)) {
                continue;
            }
            if self.variant_ready(features, &[pass], ViewLayer::World, false) {
                self.layouts.note_variant(
                    &self.gpu.device,
                    &mut self.pipelines,
                    features,
                    pass,
                    ViewLayer::World,
                    false,
                );
                self.debris.drawable.insert((features, pass));
                // What was drawn as before is given its own colours.
                self.debris.rebatched = true;
            } else {
                self.debris.wanted.insert((features, pass));
            }
        }
    }

    /// Move the debris to where this frame shows it.
    pub(crate) fn flush_debris(&mut self) {
        self.ready_debris_looks();
        if let Some(particles) = &self.particles.card {
            self.debris.flush(&self.gpu, particles, &self.particles.air);
        }
    }

    /// Give a fresh renderer another's debris.
    pub(crate) fn adopt_debris(&mut self, living: super::LivingDebris, words: &[u32]) {
        if living.is_empty() || self.ready_debris().is_err() {
            return;
        }
        let shifted = self.particles.shifted();
        let mut debris = std::mem::replace(&mut self.debris, super::Debris::new(false));
        // Each look is bound by the renderer, which has none meanwhile.
        let mut looks = BTreeMap::new();
        for look in living.looks() {
            looks
                .entry(format!("{look:?}"))
                .or_insert_with(|| self.debris_look(look));
        }
        debris.wanted.append(&mut self.debris.wanted);
        debris.adopt(living, words, shifted, &mut |look| {
            looks.get(&format!("{look:?}")).cloned().flatten()
        });
        self.debris = debris;
    }

    /// Draw the living debris that blends, or the rest, with the pipelines
    /// that draw the world's parts; `frame` binds what is not its material's.
    pub(crate) fn draw_debris<'a>(
        &'a self,
        pass: &mut wgpu::RenderPass<'_>,
        blended: bool,
        pipeline: impl Fn(Pass, Features) -> Option<&'a wgpu::RenderPipeline>,
    ) -> Encoded {
        let mut encoded = Encoded::default();
        let Some(card) = &self.debris.card else {
            return encoded;
        };
        let mut last = None;
        let mut bound = false;
        for draw in self.debris.draws(blended) {
            let drawn = (draw.look.features, draw.look.pass);
            if !self.debris.drawable.contains(&drawn) {
                continue;
            }
            if last != Some(drawn) {
                let Some(pipeline) = pipeline(draw.look.pass, draw.look.features) else {
                    continue;
                };
                pass.set_pipeline(pipeline);
                encoded.pipeline_binds += 1;
                last = Some(drawn);
            }
            if !bound {
                // Every cube draws the one index buffer.
                let indices = card.cubes[0].indices.slice();
                pass.set_index_buffer(indices, wgpu::IndexFormat::Uint32);
                bound = true;
            }
            pass.set_bind_group(1, &draw.look.material, &[]);
            let faces = &draw.look.faces;
            let corners = FACE_INDICES as u32;
            pass.draw_indexed(faces.start * corners..faces.end * corners, 0, draw.slots);
            encoded.draws += 1;
            encoded.draw_calls += 1;
        }
        encoded
    }

    /// Living pieces of debris, as the processor knows them, for diagnostics
    /// and tests.
    pub fn debris_count(&self) -> usize {
        self.debris.alive()
    }

    /// Where each living piece of debris is and how far it reaches from
    /// there, waiting for the card: for tests.
    pub fn read_debris(&mut self) -> Vec<(Vec3, f32)> {
        self.flush_debris();
        let mut words = Vec::new();
        let living = self.debris.read(&self.gpu, &mut words);
        living.places(&words)
    }
}
