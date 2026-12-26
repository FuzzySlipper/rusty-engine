//! Cube objects: the files that bodies are placed from (`voxel_asset`'s packed
//! `.cubeobject`). A file is read once into a body for each part of it, and what
//! is placed is a copy of that, which shares its cells, mesh, shape and mass
//! ([`VoxelBodyKind`]) until something changes it.

use std::collections::BTreeMap;

use core_space::Direction6;
use engine_spatial::{GluedParts, VoxelBodyKind};
use svc_cube_faces::{state_direction, state_tile_point};
use voxel_asset::cube_object::{self, CubeObject, ObjectBody, ObjectPicture, Side, Stands};

use super::*;
use crate::composition::borrowed_utf8;

#[derive(Default)]
pub(super) struct Models {
    models: BTreeMap<u64, Model>,
    last: u64,
    last_kind: u64,
}

struct Model {
    object: CubeObject,
    /// The material slot of each of the object's surfaces.
    slots: Vec<u16>,
    parts: Vec<Part>,
}

/// What is copied for one of the object's bodies.
struct Part {
    held: VoxelBody,
    /// The same with nothing that holds it.
    loose: VoxelBody,
}

impl Models {
    fn open(&mut self, object: CubeObject) -> u64 {
        let slots = (1..=object.surfaces.len()).map(|slot| slot as u16);
        let mut model = Model {
            slots: slots.collect(),
            parts: Vec::new(),
            object,
        };
        self.fill(&mut model);
        self.last += 1;
        self.models.insert(self.last, model);
        self.last
    }

    fn get(&self, handle: NativeVoxelBodyModelHandle) -> Result<&Model, CsharpEngineServicesError> {
        let model = self.models.get(&handle.value);
        model.ok_or_else(|| refused(format!("voxel body model {} is gone", handle.value)))
    }

    /// Makes the bodies that are copied, each of a new kind.
    fn fill(&mut self, model: &mut Model) {
        let bodies = model.object.bodies.iter();
        model.parts = bodies
            .map(|body| {
                self.last_kind += 1;
                model.body(body, VoxelBodyKind(self.last_kind))
            })
            .collect();
    }
}

impl Model {
    /// What a cell of a look, from 1, is.
    fn look(&self, look: u32) -> VoxelValue {
        let Some(look) = (look as usize)
            .checked_sub(1)
            .and_then(|at| self.object.looks.get(at))
        else {
            return VoxelValue::EMPTY;
        };
        match self.slots[usize::from(look.surface)] {
            0 => VoxelValue::EMPTY,
            slot => VoxelValue::solid_raw(slot)
                .with_state(VoxelState::from_raw(look.state).unwrap_or_default()),
        }
    }

    /// How each of the looks with a picture shows it.
    fn fits(&self, number: usize, picture: &ObjectPicture) -> Vec<NativeVoxelBodyModelPictureFit> {
        let side = match picture.side {
            Side::North => Direction6::NegZ,
            Side::East => Direction6::PosX,
            Side::South => Direction6::PosZ,
            Side::West => Direction6::NegX,
            Side::Top => Direction6::PosY,
            Side::Under => Direction6::NegY,
        };
        let mut fits: Vec<NativeVoxelBodyModelPictureFit> = Vec::new();
        for &number_of_look in &picture.looks {
            let look = &self.object.looks[number_of_look as usize - 1];
            let value = native_value(self.look(number_of_look));
            // The corners of the box where the cells count their textures.
            let [a, b] = [picture.from, picture.to]
                .map(|corner| state_tile_point(side, corner.map(i64::from), look.state));
            let [(low_u, wide), (low_v, high)] =
                [0, 1].map(|axis| (a[axis].min(b[axis]), (a[axis] - b[axis]).abs()));
            // Its upper left is at the far corner of a cell that stands the other
            // way, which has a picture on its top and one under it.
            let backwards = (picture.turn).is_some_and(|turn| turn != look.state & 3);
            let laid = |low: f32, length: f32| match backwards {
                true => (-1.0 / length, (low + length) / length),
                false => (1.0 / length, -low / length),
            };
            let ((scale_u, offset_u), (scale_v, offset_v)) = (laid(low_u, wide), laid(low_v, high));
            let fit = NativeVoxelBodyModelPictureFit {
                picture: number as u32,
                material_slot: value.material_slot,
                variant: u32::from(look.state >> 2),
                plain_variant: u32::from(look.plain),
                face: match state_direction(side, look.state) {
                    Direction6::PosX => NativeSpatialFace::PosX,
                    Direction6::NegX => NativeSpatialFace::NegX,
                    Direction6::PosY => NativeSpatialFace::PosY,
                    Direction6::NegY => NativeSpatialFace::NegY,
                    Direction6::PosZ => NativeSpatialFace::PosZ,
                    Direction6::NegZ => NativeSpatialFace::NegZ,
                },
                texture_scale: NativeVec2 {
                    x: scale_u,
                    y: scale_v,
                },
                texture_offset: NativeVec2 {
                    x: offset_u,
                    y: offset_v,
                },
            };
            if value.material_slot != 0 && !fits.contains(&fit) {
                fits.push(fit);
            }
        }
        fits
    }

    fn body(&self, body: &ObjectBody, kind: VoxelBodyKind) -> Part {
        let [x, y, z] = body.size;
        let dims = ChunkDims::new(x, y, z).expect("a packed body has cells");
        let looks: Vec<_> = body.cells().collect();
        let values: Vec<_> = looks.iter().map(|&look| self.look(look)).collect();
        let [east, up, south] = body.corner.map(i64::from);
        let origin = VoxelCoord::new(east, up, south);
        let mut loose = VoxelBody::new(dims, self.object.cell_size, &values)
            .expect("a packed body has a cell for each of its grid")
            .with_texture_origin(origin)
            .of_kind(kind);
        let look = |look: u32| {
            (look as usize)
                .checked_sub(1)
                .map(|at| &self.object.looks[at])
        };
        if !self.object.glues.is_empty() {
            let parts = (looks.iter())
                .map(|&cell| look(cell).map_or(0, |look| look.part as u8))
                .collect();
            // What is of one piece is as strong as what it is made of.
            let glues = std::iter::once(1.0).chain(self.object.glues.iter().copied());
            let parts = GluedParts::new(dims, origin, parts, glues.collect());
            loose = loose.with_parts(Arc::new(parts));
        }
        let held = (looks.iter().enumerate())
            .filter(|&(_, &cell)| look(cell).is_some_and(|look| look.held))
            .map(|(at, _)| {
                let at = at as u32;
                LocalVoxelCoord::new(at % x, at / x % y, at / (x * y))
            });
        Part {
            held: loose.clone().with_support(held),
            loose,
        }
    }
}

fn text(value: &str) -> NativeUtf8Slice {
    NativeUtf8Slice {
        bytes: value.as_ptr(),
        len: value.len(),
    }
}

fn vector([x, y, z]: [f32; 3], scale: f64) -> NativeVec3 {
    let scaled = |value: f32| (f64::from(value) * scale) as f32;
    NativeVec3 {
        x: scaled(x),
        y: scaled(y),
        z: scaled(z),
    }
}

/// Where the first corner of a part's grid is, in metres from the object's
/// origin.
fn corner(object: &CubeObject, body: &ObjectBody) -> [f64; 3] {
    body.corner.map(|at| f64::from(at) * object.cell_size)
}

/// The rows a model's result lends, with the names they point at.
struct Rows {
    surfaces: Vec<NativeVoxelBodyModelSurface>,
    parts: Vec<NativeVoxelBodyModelPart>,
    lamps: Vec<NativeVoxelBodyModelLamp>,
    lamp_cells: Vec<NativeVoxelBodyModelLampCell>,
    pictures: Vec<NativeVoxelBodyModelPicture>,
    picture_fits: Vec<NativeVoxelBodyModelPictureFit>,
}

impl RuntimeVoxelBodiesBridge {
    fn open_model(
        &mut self,
        request: &NativeVoxelBodyModelOpenRequest,
    ) -> Result<NativeVoxelBodyModelHandle, CsharpEngineServicesError> {
        // SAFETY: the generated caller keeps the path for the call.
        let path =
            unsafe { borrowed_utf8(request.path.bytes, request.path.len, "voxel body model")? };
        let content = self.presentations.appearance()?.content_path(path)?;
        let object = cube_object::read(&content.bytes)
            .map_err(|error| refused(format!("`{path}` was not opened: {error}")))?;
        Ok(NativeVoxelBodyModelHandle {
            value: self.models.open(object),
        })
    }

    fn destroy_model(
        &mut self,
        model: NativeVoxelBodyModelHandle,
    ) -> Result<(), CsharpEngineServicesError> {
        self.models.models.remove(&model.value);
        Ok(())
    }

    fn set_model_slots(
        &mut self,
        request: &NativeVoxelBodyModelSlotsRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        // SAFETY: the generated caller keeps the request's array for the call.
        let slots =
            unsafe { borrowed_slice(request.slots, request.slots_len, "voxel body model slots")? };
        let surfaces = self.models.get(request.model)?.object.surfaces.len();
        if slots.len() != surfaces {
            return Err(refused(format!(
                "a model of {surfaces} surfaces takes a material slot for each; {} were given",
                slots.len()
            )));
        }
        let slots = slots.iter().map(|&value| slot(value));
        let slots = slots.collect::<Result<_, _>>()?;
        let mut model = (self.models.models)
            .remove(&request.model.value)
            .expect("it was just there");
        model.slots = slots;
        self.models.fill(&mut model);
        self.models.models.insert(request.model.value, model);
        Ok(())
    }

    fn read_model(
        &mut self,
        handle: NativeVoxelBodyModelHandle,
    ) -> Result<NativeVoxelBodyModelResult, CsharpEngineServicesError> {
        let model = self.models.get(handle)?;
        let object = &model.object;
        let cell_size = object.cell_size;
        let parts = object.bodies.iter().zip(&model.parts);
        let parts = parts.map(|(body, part)| {
            let hinge = body.hinge.as_ref();
            let state = part.held.state();
            NativeVoxelBodyModelPart {
                name: text(&body.part),
                size: native_size(part.held.dims()),
                corner: narrow(corner(object, body)),
                solid_count: state.solid_count,
                support_count: state.support_count,
                hinged: hinge.is_some(),
                hinge_part: hinge.map_or(0, |hinge| hinge.on),
                hinge_pivot: hinge
                    .map_or_else(Default::default, |hinge| vector(hinge.pivot, cell_size)),
                hinge_axis: hinge.map_or_else(Default::default, |hinge| vector(hinge.axis, 1.0)),
                hinge_min: hinge.map_or(0.0, |hinge| hinge.from.to_radians()),
                hinge_max: hinge.map_or(0.0, |hinge| hinge.to.to_radians()),
                hinge_drag: hinge.map_or(0.0, |hinge| hinge.drag),
            }
        });
        let mut lamp_cells = Vec::new();
        let lamps = object.lamps.iter().enumerate().map(|(number, lamp)| {
            let cells = object.bodies[lamp.body as usize].cells();
            for &look in &lamp.looks {
                let spent = lamp.spent.iter().find(|[from, _]| *from == look);
                lamp_cells.push(NativeVoxelBodyModelLampCell {
                    lamp: number as u32,
                    shines: native_value(model.look(look)),
                    spent: native_value(model.look(spent.map_or(look, |&[_, to]| to))),
                });
            }
            NativeVoxelBodyModelLamp {
                name: text(&lamp.name),
                part: lamp.body,
                position: vector(lamp.at, cell_size),
                color: vector(lamp.color, 1.0),
                candela: lamp.candela,
                reach: lamp.reach,
                aimed: lamp.aim.is_some(),
                aim: lamp
                    .aim
                    .map_or_else(Default::default, |aim| vector(aim, 1.0)),
                angle: lamp.angle.to_radians(),
                cell_count: cells.filter(|look| lamp.looks.contains(look)).count() as u32,
            }
        });
        let surface = |name: &String| NativeVoxelBodyModelSurface { name: text(name) };
        // The names are the model's, which stays as it is while this is lent: any
        // call that could take it away is a VoxelBodies call.
        let rows = Rows {
            surfaces: object.surfaces.iter().map(surface).collect(),
            parts: parts.collect(),
            lamps: lamps.collect(),
            lamp_cells,
            pictures: (object.pictures.iter())
                .map(|picture| NativeVoxelBodyModelPicture {
                    name: text(&picture.name),
                    shows: text(&picture.shows),
                })
                .collect(),
            picture_fits: (object.pictures.iter().enumerate())
                .flat_map(|(number, picture)| model.fits(number, picture))
                .collect(),
        };
        let result = NativeVoxelBodyModelResult {
            id: text(&object.id),
            cell_size,
            stands: match object.stands {
                Stands::Floor => NativeVoxelBodyModelStands::Floor,
                Stands::Wall => NativeVoxelBodyModelStands::Wall,
                Stands::Ceiling => NativeVoxelBodyModelStands::Ceiling,
            },
            surfaces: rows.surfaces.as_ptr(),
            surfaces_len: rows.surfaces.len(),
            parts: rows.parts.as_ptr(),
            parts_len: rows.parts.len(),
            lamps: rows.lamps.as_ptr(),
            lamps_len: rows.lamps.len(),
            lamp_cells: rows.lamp_cells.as_ptr(),
            lamp_cells_len: rows.lamp_cells.len(),
            pictures: rows.pictures.as_ptr(),
            pictures_len: rows.pictures.len(),
            picture_fits: rows.picture_fits.as_ptr(),
            picture_fits_len: rows.picture_fits.len(),
        };
        self.result.hold(rows);
        Ok(result)
    }

    fn place(
        &mut self,
        request: &NativeVoxelBodyPlaceRequest,
    ) -> Result<NativeVoxelBodyHandle, CsharpEngineServicesError> {
        let model = self.models.get(request.model)?;
        let at = request.part as usize;
        let (Some(part), Some(body)) = (model.parts.get(at), model.object.bodies.get(at)) else {
            return Err(refused(format!(
                "`{}` has {} parts, and no part {at}",
                model.object.id,
                model.parts.len()
            )));
        };
        let stands = pose(request.transform)?;
        let copied = if request.loose {
            &part.loose
        } else {
            &part.held
        };
        let placed = copied.clone().with_pose(VoxelBodyPose {
            translation: stands.to_world(corner(&model.object, body)),
            rotation: stands.rotation,
        });
        if placed.occupied().is_none() {
            return Err(refused(format!(
                "nothing of part {at} of `{}` has a material slot",
                model.object.id
            )));
        }
        Ok(NativeVoxelBodyHandle {
            value: self.bodies.insert(placed).0,
        })
    }

    fn restore(
        &mut self,
        request: &NativeVoxelBodyRestoreRequest,
    ) -> Result<NativeVoxelBodyHandle, CsharpEngineServicesError> {
        // SAFETY: the generated caller keeps the request's array for the call.
        let cells =
            unsafe { borrowed_slice(request.cells, request.cells_len, "voxel body cells")? };
        let model = self.models.get(request.model)?;
        let part = model.parts.get(request.part as usize).ok_or_else(|| {
            refused(format!(
                "`{}` has no part {}",
                model.object.id, request.part
            ))
        })?;
        let NativeVoxelBodyCell { x, y, z } = request.size;
        let dims = ChunkDims::new(x, y, z)
            .filter(|dims| dims.volume() == cells.len() as u64)
            .ok_or_else(|| {
                refused(format!(
                    "a body of {x} by {y} by {z} cells takes a value for each; {} were given",
                    cells.len()
                ))
            })?;
        let values = (cells.iter())
            .map(|cell| value(cell.material_slot, cell.state))
            .collect::<Result<Vec<_>, _>>()?;
        let origin = request.texture_origin;
        let origin = VoxelCoord::new(origin.x, origin.y, origin.z);
        let mut body = VoxelBody::new(dims, model.object.cell_size, &values)
            .map_err(|error| refused(error.to_string()))?
            .with_texture_origin(origin)
            .with_pose(pose(request.transform)?);
        if body.occupied().is_none() {
            return Err(refused("a voxel body has at least one solid cell"));
        }
        if let Some(parts) = part.loose.parts() {
            body = body.with_parts(Arc::clone(parts));
        }
        if !request.loose {
            let (from, to) = (part.held.texture_origin().to_array(), origin.to_array());
            let held = part.held.support().iter().filter_map(|cell| {
                let cell = cell.to_array();
                let at = |axis: usize| {
                    let at = u32::try_from(from[axis] + i64::from(cell[axis]) - to[axis]).ok()?;
                    (at < dims.to_array()[axis]).then_some(at)
                };
                Some(LocalVoxelCoord::new(at(0)?, at(1)?, at(2)?))
            });
            let held: Vec<_> = held.collect();
            body = body.with_support(held);
        }
        Ok(NativeVoxelBodyHandle {
            value: self.bodies.insert(body).0,
        })
    }
}

pub(super) unsafe extern "C" fn open_model(
    context: *mut c_void,
    request: *const NativeVoxelBodyModelOpenRequest,
    result: *mut NativeVoxelBodyModelHandle,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        error,
        |bridge: &mut RuntimeVoxelBodiesBridge| bridge.open_model(&*request),
    )
}

pub(super) unsafe extern "C" fn destroy_model(
    context: *mut c_void,
    model: NativeVoxelBodyModelHandle,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        error,
        |bridge: &mut RuntimeVoxelBodiesBridge| bridge.destroy_model(model),
    )
}

pub(super) unsafe extern "C" fn set_model_slots(
    context: *mut c_void,
    request: *const NativeVoxelBodyModelSlotsRequest,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        error,
        |bridge: &mut RuntimeVoxelBodiesBridge| bridge.set_model_slots(&*request),
    )
}

pub(super) unsafe extern "C" fn read_model(
    context: *mut c_void,
    model: NativeVoxelBodyModelHandle,
    result: *mut NativeVoxelBodyModelResult,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        error,
        |bridge: &mut RuntimeVoxelBodiesBridge| bridge.read_model(model),
    )
}

pub(super) unsafe extern "C" fn place(
    context: *mut c_void,
    request: *const NativeVoxelBodyPlaceRequest,
    result: *mut NativeVoxelBodyHandle,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        error,
        |bridge: &mut RuntimeVoxelBodiesBridge| bridge.place(&*request),
    )
}

pub(super) unsafe extern "C" fn restore(
    context: *mut c_void,
    request: *const NativeVoxelBodyRestoreRequest,
    result: *mut NativeVoxelBodyHandle,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        error,
        |bridge: &mut RuntimeVoxelBodiesBridge| bridge.restore(&*request),
    )
}

#[cfg(test)]
mod tests {
    use voxel_asset::cube_object::pack;

    use super::*;

    /// The corner that a picture has at its upper left, and the one at its lower
    /// right, by how whoever looks at the side sees them.
    #[test]
    fn a_picture_lies_the_right_way_round_on_every_side() {
        let (west, east, down, up, north, south) = (-2, 3, 0, 4, -1, 2);
        for (side, turn, first, last) in [
            ("south", 0, [west, up, south], [east, down, south]),
            ("north", 0, [east, up, north], [west, down, north]),
            ("east", 0, [east, up, south], [east, down, north]),
            ("west", 0, [west, up, north], [west, down, south]),
            ("top", 0, [west, up, north], [east, up, south]),
            ("under", 0, [east, down, north], [west, down, south]),
            // By the clock for whoever looks at it: its upper edge goes to the right.
            ("top", 1, [east, up, north], [west, up, south]),
            ("under", 1, [west, down, north], [east, down, south]),
            ("top", 2, [east, up, south], [west, up, north]),
        ] {
            // The cubes themselves may be turned too.
            for own in 0..4 {
                let turned = if turn > 0 {
                    format!(r#", "turn": {turn}"#)
                } else {
                    String::new()
                };
                let text = format!(
                    r#"{{ "type": "voxel_model", "id": "box", "size": [5, 3, 4],
                        "legend": {{ "w": {{ "surface": "pine", "turn": {own} }} }},
                        "layers": [{{ "times": 4, "rows": ["wwwww", "wwwww", "wwwww"] }}],
                        "pictures": {{ "a": {{ "side": "{side}", "marks": ["w"]{turned} }} }} }}"#
                );
                let what = format!("{side}, turned {turn}, of cubes turned {own}");
                assert_laid(&text, 0, [first, last], &what);
            }
        }
    }

    /// Cubes that show a picture on their top and one on their underside stand
    /// for the first of them, and the other lies on them backwards.
    #[test]
    fn a_picture_on_top_and_one_under_the_same_cubes_both_lie_the_right_way_round() {
        let (west, east, down, up, north, south) = (-2, 3, 0, 1, -1, 2);
        let over = [
            [[west, up, north], [east, up, south]],
            [[east, up, north], [west, up, south]],
            [[east, up, south], [west, up, north]],
            [[west, up, south], [east, up, north]],
        ];
        let under = [
            [[east, down, north], [west, down, south]],
            [[west, down, north], [east, down, south]],
            [[west, down, south], [east, down, north]],
            [[east, down, south], [west, down, north]],
        ];
        for (top, bottom) in [(0, 0), (0, 2), (1, 1), (3, 1), (2, 0)] {
            let text = format!(
                r#"{{ "type": "voxel_model", "id": "tray", "size": [5, 3, 1], "legend": {{ "w": "pine" }},
                    "layers": [{{ "rows": ["wwwww", "wwwww", "wwwww"] }}],
                    "pictures": {{ "a": {{ "side": "top", "marks": ["w"], "turn": {top} }},
                        "b": {{ "side": "under", "marks": ["w"], "turn": {bottom} }} }} }}"#
            );
            let what = format!("turned {top} on top and {bottom} under it");
            assert_laid(&text, 0, over[top], &what);
            assert_laid(&text, 1, under[bottom], &what);
        }
    }

    /// Picture `number` of the model has its first corner at `corners`' first,
    /// and its last there too.
    fn assert_laid(text: &str, number: usize, corners: [[i64; 3]; 2], what: &str) {
        let packed = pack(text).expect("a file").remove(0);
        let mut models = Models::default();
        let opened = models.open(packed.object.expect(what));
        let model = &models.models[&opened];
        let picture = &model.object.pictures[number];
        let fits = model.fits(number, picture);
        let [fit] = fits[..] else {
            panic!("one way to show it: {fits:?}");
        };
        let state = model.object.looks[picture.looks[0] as usize - 1].state;
        assert_eq!(
            (fit.material_slot, fit.variant, fit.plain_variant),
            (1, u32::from(state >> 2), 0)
        );
        let facing = match picture.side {
            Side::South => Direction6::PosZ,
            Side::North => Direction6::NegZ,
            Side::East => Direction6::PosX,
            Side::West => Direction6::NegX,
            Side::Top => Direction6::PosY,
            Side::Under => Direction6::NegY,
        };
        for (corner, place) in corners.into_iter().zip([0.0, 1.0]) {
            let [u, v] = state_tile_point(facing, corner, state);
            let shown = [
                u * fit.texture_scale.x + fit.texture_offset.x,
                v * fit.texture_scale.y + fit.texture_offset.y,
            ];
            let near = shown.iter().all(|at| (at - place).abs() < 1e-5);
            assert!(
                near,
                "{what}: {corner:?} shows {shown:?} of picture {number}, not {place}"
            );
        }
    }
}
