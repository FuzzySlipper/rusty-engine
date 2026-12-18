//! Splat primitives in an animated GLB (`docs/splat-characters.md`): a
//! `POINTS` primitive whose points are Gaussians, with `POSITION` (centres),
//! `_ROTATION` (xyzw), `_SCALE` (standard deviations in metres) and `_COLOR`
//! (sRGB-encoded rgb, linear opacity), or cards (`extras.splatKind =
//! "billboard"`): textured rectangles with `POSITION`, `_ROTATION`, `_SCALE`
//! (half-extents) and `_TILE_ORIGIN` (their tile of an embedded atlas). Either
//! is skinned by `JOINTS_0`/`WEIGHTS_0` when the node that draws it has a
//! skin. The renderer reads the bytes as admitted (`render-wgpu` `glb.rs`);
//! admission measures the bounds.

use voxel_convert::{ImportMode, MeshSourceBounds, ParsedGltf};

use crate::{ImportCode, ImportDiagnostic};

/// How far past its centre a Gaussian's bounds reach, in standard
/// deviations: its drawn quad's reach, 2·sqrt(2)σ, rounded up.
const BOUNDS_SIGMAS: f64 = 3.0;

/// The attributes a splat primitive carries besides `POSITION`.
const SPLAT_ATTRIBUTES: [&str; 3] = ["ROTATION", "SCALE", "COLOR"];

/// The attributes a card primitive carries besides `POSITION`.
const CARD_ATTRIBUTES: [&str; 3] = ["ROTATION", "SCALE", "TILE_ORIGIN"];

/// What a card primitive's `extras.splatKind` says.
const CARD_KIND: &str = "billboard";

/// Whether `primitive` is a splat figure's matte inset core: `TRIANGLES`
/// marked `extras.splatCore = true`.
pub(crate) fn is_core_primitive(primitive: &gltf::Primitive<'_>) -> bool {
    primitive.mode() == gltf::mesh::Mode::Triangles
        && extras(primitive).is_some_and(|extras| {
            extras.get("splatCore").and_then(|core| core.as_bool()) == Some(true)
        })
}

/// Whether `primitive` is a hybrid splat figure's full-surface textured base
/// mesh: `TRIANGLES` marked `extras.splatBaseMesh = true`. Unlike a matte
/// inset core, it carries its own PBR material and stays drawn at all
/// distances as the splat detail layer fades over it.
pub(crate) fn is_base_mesh_primitive(primitive: &gltf::Primitive<'_>) -> bool {
    primitive.mode() == gltf::mesh::Mode::Triangles
        && extras(primitive).is_some_and(|extras| {
            extras.get("splatBaseMesh").and_then(|base| base.as_bool()) == Some(true)
        })
}

/// Whether `primitive` is a splat primitive: `POINTS` with `_SCALE`, or
/// `POINTS` marked as cards.
pub(crate) fn is_splat_primitive(primitive: &gltf::Primitive<'_>) -> bool {
    primitive.mode() == gltf::mesh::Mode::Points
        && (primitive
            .get(&gltf::Semantic::Extras("SCALE".to_owned()))
            .is_some()
            || is_card_primitive(primitive))
}

/// Whether `primitive` is a card primitive: `POINTS` with
/// `extras.splatKind = "billboard"`.
pub(crate) fn is_card_primitive(primitive: &gltf::Primitive<'_>) -> bool {
    primitive.mode() == gltf::mesh::Mode::Points
        && extras(primitive).is_some_and(|extras| {
            extras.get("splatKind").and_then(|kind| kind.as_str()) == Some(CARD_KIND)
        })
}

fn extras(primitive: &gltf::Primitive<'_>) -> Option<serde_json::Value> {
    primitive
        .extras()
        .as_ref()
        .and_then(|raw| serde_json::from_str(raw.get()).ok())
}

/// `None` for a GLB without splat primitives. For one with them: the
/// Gaussians' bounds at rest, every node's splats in its model space and a
/// skinned node's in bind space, or why the GLB is refused. A trusted
/// `checks` warns of what it perceives and measures what it can.
pub(crate) fn measure(
    parsed: &ParsedGltf<'_>,
    checks: &mut ImportMode<ImportDiagnostic>,
) -> Option<Result<MeshSourceBounds, ImportDiagnostic>> {
    let document = &parsed.document;
    let splats = document
        .meshes()
        .flat_map(|mesh| mesh.primitives().collect::<Vec<_>>())
        .any(|primitive| is_splat_primitive(&primitive));
    if !splats {
        return None;
    }
    Some(measure_splats(parsed, checks))
}

fn measure_splats(
    parsed: &ParsedGltf<'_>,
    checks: &mut ImportMode<ImportDiagnostic>,
) -> Result<MeshSourceBounds, ImportDiagnostic> {
    let document = &parsed.document;
    if document.animations().next().is_some() {
        // A trusted import lists no clips for the splats.
        checks.perceived(ImportDiagnostic::error(
            ImportCode::UnsupportedFeature,
            "source.animations",
            "a GLB with splat primitives does not carry clips of its own yet",
            "export the clips as a clip pack and the splats without animations",
        ))?;
    }
    let blob = parsed.blob.as_deref();
    let data = |buffer: gltf::Buffer<'_>| match buffer.source() {
        gltf::buffer::Source::Bin => blob,
        gltf::buffer::Source::Uri(_) => None,
    };
    // Cards draw in runs by their atlas, so one GLB's cards share one, and a
    // GLB is cards or Gaussians.
    let mut kinds = (false, false);
    let mut atlas = None;
    for mesh in document.meshes() {
        // A core stands inside its mesh's splats: one, beside them.
        let cores = mesh.primitives().filter(is_core_primitive).count();
        let splats = mesh
            .primitives()
            .any(|primitive| is_splat_primitive(&primitive));
        if cores > 1 || (cores == 1 && !splats) {
            checks.perceived(ImportDiagnostic::error(
                ImportCode::UnsupportedFeature,
                format!("source.meshes[{}]", mesh.index()),
                "a splat mesh has at most one core, beside its splats",
                "export one core primitive in the mesh of the splats it fills",
            ))?;
        }
        for primitive in mesh.primitives() {
            let path = format!(
                "source.meshes[{}].primitives[{}]",
                mesh.index(),
                primitive.index()
            );
            if is_core_primitive(&primitive) {
                check_drawn_primitive(document, &mesh, &primitive, &path, data, true, checks)?;
                continue;
            }
            if is_base_mesh_primitive(&primitive) {
                if primitive.get(&gltf::Semantic::Positions).is_none() {
                    // A trusted import measures the splats without it.
                    checks.perceived(ImportDiagnostic::error(
                        ImportCode::MalformedSource,
                        format!("{path}.attributes.POSITION"),
                        "a splat base mesh primitive must carry POSITION",
                        "export POSITION on every splatBaseMesh primitive",
                    ))?;
                }
                check_drawn_primitive(document, &mesh, &primitive, &path, data, false, checks)?;
                continue;
            }
            if !is_splat_primitive(&primitive) {
                // A trusted import measures the splats without it; the
                // renderer draws it as it draws any primitive, so what the
                // renderer reads by vertex is checked as for a core.
                checks.perceived(ImportDiagnostic::error(
                    ImportCode::UnsupportedFeature,
                    path.clone(),
                    "a GLB with splat primitives has only splat primitives",
                    "export triangle meshes in a GLB of their own",
                ))?;
                check_drawn_primitive(document, &mesh, &primitive, &path, data, false, checks)?;
                continue;
            }
            if is_card_primitive(&primitive) {
                kinds.1 = true;
                // The atlas and the albedo atlas (or none) a run draws with.
                // The renderer uploads each atlas a card primitive names.
                let pair = check_card_primitive(document, &primitive, &path, checks)?;
                if pair.is_some() && atlas.is_some_and(|atlas| Some(atlas) != pair) {
                    checks.perceived(ImportDiagnostic::error(
                        ImportCode::UnsupportedFeature,
                        format!("{path}.extras.bbsplat"),
                        "a GLB's card primitives share one atlas and one albedo atlas, or none",
                        "pack every card primitive's tiles into one atlas, and its albedo into one albedo atlas on the same tiles",
                    ))?;
                }
                atlas = atlas.or(pair);
            } else {
                kinds.0 = true;
                check_splat_primitive(document, mesh.index(), &primitive, &path, data, checks)?;
            }
            if kinds.0 && kinds.1 {
                // The renderer draws each primitive's splats as their own set.
                checks.perceived(ImportDiagnostic::error(
                    ImportCode::UnsupportedFeature,
                    path,
                    "a GLB with splat primitives has Gaussians or cards, not both",
                    "export the Gaussians and the cards in GLBs of their own",
                ))?;
            }
        }
    }
    if !checks.is_trusted() {
        check_inverse_binds(document)?;
    }
    check_finite(document, data, checks)?;
    let parents = parents(document);
    let mut min = [f64::MAX; 3];
    let mut max = [f64::MIN; 3];
    for node in document.nodes() {
        let Some(mesh) = node.mesh() else {
            continue;
        };
        let model = if node.skin().is_some() {
            IDENTITY
        } else {
            model_matrix(document, &parents, node.index())
        };
        // A core stands inside the splats and does not widen their bounds; a
        // full-surface base mesh does, so sparse detail-shell splats keep full
        // figure bounds.
        for primitive in mesh
            .primitives()
            .filter(|primitive| !is_core_primitive(primitive))
        {
            if is_base_mesh_primitive(&primitive) {
                // The renderer leaves out one without vertices.
                let Some(positions) = primitive
                    .get(&gltf::Semantic::Positions)
                    .filter(|positions| positions.count() > 0)
                else {
                    continue;
                };
                let Some(positions) = floats::<3>(positions, data, checks)? else {
                    continue;
                };
                for vertex in &positions {
                    let point = transform_point(&model, *vertex);
                    for axis in 0..3 {
                        min[axis] = min[axis].min(point[axis]);
                        max[axis] = max[axis].max(point[axis]);
                    }
                }
                continue;
            }
            // A trusted import measures a primitive it can read: one
            // without the centres and reaches checked above is left out.
            let (Some(centres), Some(scale)) = (
                primitive.get(&gltf::Semantic::Positions),
                primitive.get(&gltf::Semantic::Extras("SCALE".to_owned())),
            ) else {
                continue;
            };
            let Some(centres) = floats::<3>(centres, data, checks)? else {
                continue;
            };
            // A Gaussian reaches three standard deviations along its longest
            // axis; a card its half-diagonal.
            let reaches: Vec<f64> = if is_card_primitive(&primitive) {
                let Some(halves) = floats::<2>(scale, data, checks)? else {
                    continue;
                };
                halves.iter().map(|half| half[0].hypot(half[1])).collect()
            } else {
                let Some(scales) = floats::<3>(scale, data, checks)? else {
                    continue;
                };
                scales
                    .iter()
                    .map(|scale| BOUNDS_SIGMAS * scale.iter().fold(0.0f64, |a, b| a.max(b.abs())))
                    .collect()
            };
            for (centre, reach) in centres.iter().zip(&reaches) {
                let point = transform_point(&model, *centre);
                // The reach is a sphere; under the model's scale it reaches
                // as far as its largest axis stretches it.
                let reach = reach * max_axis_scale(&model);
                for axis in 0..3 {
                    min[axis] = min[axis].min(point[axis] - reach);
                    max[axis] = max[axis].max(point[axis] + reach);
                }
            }
        }
    }
    if min[0] > max[0] {
        // A trusted import gives it empty bounds, as a clip pack has.
        checks.perceived(ImportDiagnostic::error(
            ImportCode::MalformedSource,
            "source.nodes",
            "no node draws the GLB's splat primitives",
            "place the splat mesh on a node of the scene",
        ))?;
        return Ok(MeshSourceBounds {
            min: [0.0; 3],
            max: [0.0; 3],
        });
    }
    Ok(MeshSourceBounds { min, max })
}

/// A tool refuses a value that is not finite in any float stream the
/// renderer reads: a primitive's attributes, its morph targets' positions and
/// a skin's inverse bind matrices. A running product reads none of them for it.
fn check_finite<'a, 's>(
    document: &'a gltf::Document,
    data: impl Clone + Fn(gltf::Buffer<'a>) -> Option<&'s [u8]>,
    checks: &ImportMode<ImportDiagnostic>,
) -> Result<(), ImportDiagnostic> {
    if !checks.checks_each_value() {
        return Ok(());
    }
    let mut streams = Vec::new();
    for mesh in document.meshes() {
        for primitive in mesh.primitives() {
            let splat = is_splat_primitive(&primitive);
            if !splat && primitive.mode() != gltf::mesh::Mode::Triangles {
                continue;
            }
            let path = format!(
                "source.meshes[{}].primitives[{}]",
                mesh.index(),
                primitive.index()
            );
            for (semantic, accessor) in primitive.attributes() {
                if is_read(&primitive, &semantic) {
                    streams.push((format!("{path}.attributes"), semantic.to_string(), accessor));
                }
            }
            if splat {
                continue;
            }
            for (index, target) in primitive.morph_targets().enumerate() {
                if let Some(accessor) = target.positions() {
                    let name = format!("targets[{index}].POSITION");
                    streams.push((path.clone(), name, accessor));
                }
            }
        }
    }
    for skin in document.skins() {
        if let Some(accessor) = skin.inverse_bind_matrices() {
            let path = format!("source.skins[{}]", skin.index());
            streams.push((path, "inverseBindMatrices".to_owned(), accessor));
        }
    }
    for (path, name, accessor) in streams {
        if !is_finite(accessor, data.clone()) {
            return Err(ImportDiagnostic::error(
                ImportCode::NonFiniteValue,
                format!("{path}.{name}"),
                format!("{name} holds a non-finite value"),
                "write finite values",
            ));
        }
    }
    Ok(())
}

/// Whether the renderer reads an attribute of a primitive, one it keeps.
fn is_read(primitive: &gltf::Primitive<'_>, semantic: &gltf::Semantic) -> bool {
    use gltf::Semantic;
    let card = is_card_primitive(primitive);
    let splat = is_splat_primitive(primitive);
    match semantic {
        Semantic::Positions | Semantic::Weights(0) => true,
        Semantic::Normals
        | Semantic::Tangents
        | Semantic::Colors(0)
        | Semantic::TexCoords(0 | 1) => !splat,
        Semantic::Extras(name) if card => {
            CARD_ATTRIBUTES.contains(&name.as_str()) || name == "NORMAL"
        }
        Semantic::Extras(name) if splat => {
            SPLAT_ATTRIBUTES.contains(&name.as_str())
                || OPTIONAL_SPLAT_ATTRIBUTES.contains(&name.as_str())
                || color_set_number(name).is_some()
        }
        Semantic::Extras(name) => name == "ALBEDO" && is_core_primitive(primitive),
        _ => false,
    }
}

/// Whether an accessor's floats are all finite; one of integers, of a shape
/// the renderer reads no floats of, or that [`opens`] refuses has none that
/// are not.
fn is_finite<'a, 's>(
    accessor: gltf::Accessor<'a>,
    data: impl Clone + Fn(gltf::Buffer<'a>) -> Option<&'s [u8]>,
) -> bool {
    use gltf::accessor::{DataType, Dimensions, Iter};
    fn all<const N: usize>(values: Option<Iter<'_, [f32; N]>>) -> bool
    where
        [f32; N]: gltf::accessor::Item,
    {
        values.is_none_or(|values| values.flatten().all(f32::is_finite))
    }
    if accessor.data_type() != DataType::F32 || !opens(&accessor) {
        return true;
    }
    match accessor.dimensions() {
        Dimensions::Vec2 => all(Iter::<[f32; 2]>::new(accessor, data)),
        Dimensions::Vec3 => all(Iter::<[f32; 3]>::new(accessor, data)),
        Dimensions::Vec4 => all(Iter::<[f32; 4]>::new(accessor, data)),
        Dimensions::Mat4 => Iter::<[[f32; 4]; 4]>::new(accessor, data)
            .is_none_or(|matrices| matrices.flatten().flatten().all(f32::is_finite)),
        _ => true,
    }
}

/// Whether the gltf crate reads an accessor without a panic: it does not
/// take one of no values, a sparse one that replaces none, or a view whose
/// stride is shorter than its element.
fn opens(accessor: &gltf::Accessor<'_>) -> bool {
    let strides = |view: gltf::buffer::View<'_>, element: usize| {
        view.stride().is_none_or(|stride| stride >= element)
    };
    accessor.count() > 0
        && accessor
            .view()
            .is_none_or(|view| strides(view, accessor.size()))
        && accessor.sparse().is_none_or(|sparse| {
            let indices = sparse.indices();
            sparse.count() > 0
                && strides(indices.view(), indices.index_type().size())
                && strides(sparse.values().view(), accessor.size())
        })
}

/// Check a triangle primitive the renderer keeps and reads by vertex: a
/// splat core (`core`), a splat base mesh, or an ordinary triangle primitive
/// beside the splats. A splat GLB never passes the mesh import, so what would
/// read out of range is refused here on every path: an attribute whose count
/// differs from POSITION's, a joint past the skin of a node drawing its mesh,
/// an index past its vertices. A core's own needs (POSITION, NORMAL, COLOR_0)
/// are perceived faults, and a tool refuses a core whose positions or normals
/// cannot be read.
fn check_drawn_primitive<'a, 's>(
    document: &gltf::Document,
    mesh: &gltf::Mesh<'_>,
    primitive: &'a gltf::Primitive<'a>,
    path: &str,
    data: impl Clone + Fn(gltf::Buffer<'a>) -> Option<&'s [u8]>,
    core: bool,
    checks: &mut ImportMode<ImportDiagnostic>,
) -> Result<(), ImportDiagnostic> {
    if primitive.mode() != gltf::mesh::Mode::Triangles {
        // The renderer leaves it out.
        return Ok(());
    }
    let refused = |locus: String, message: String| {
        ImportDiagnostic::error(
            ImportCode::MalformedSource,
            locus,
            message,
            "write POSITION, NORMAL and COLOR_0 (and _ALBEDO, JOINTS_0 and WEIGHTS_0) for every core vertex",
        )
    };
    let Some(positions) = primitive.get(&gltf::Semantic::Positions) else {
        // The renderer leaves a primitive without POSITION out.
        if !core {
            return Ok(());
        }
        return checks.perceived(refused(
            format!("{path}.attributes.POSITION"),
            "a splat core needs POSITION".to_owned(),
        ));
    };
    let vertices = positions.count();
    if vertices == 0 {
        // The renderer leaves it out too.
        return Ok(());
    }
    for (name, semantic, required) in [
        ("NORMAL", gltf::Semantic::Normals, core),
        ("COLOR_0", gltf::Semantic::Colors(0), core),
        (
            "_ALBEDO",
            gltf::Semantic::Extras("ALBEDO".to_owned()),
            false,
        ),
        ("JOINTS_0", gltf::Semantic::Joints(0), false),
        ("WEIGHTS_0", gltf::Semantic::Weights(0), false),
    ] {
        match primitive.get(&semantic) {
            // A trusted core without NORMAL draws with the renderer's
            // default normal (+Y) and without COLOR_0 uncoloured.
            None if required => checks.perceived(refused(
                format!("{path}.attributes.{name}"),
                format!("a splat core needs {name}"),
            ))?,
            Some(accessor) if accessor.count() != vertices => {
                return Err(ImportDiagnostic::error(
                    ImportCode::AttributeLengthMismatch,
                    format!("{path}.attributes.{name}"),
                    format!(
                        "{name} has {} values for {vertices} vertices",
                        accessor.count()
                    ),
                    "write one value of each attribute per vertex",
                ))
            }
            _ => {}
        }
    }
    if core && checks.checks_each_value() {
        use gltf::accessor::{DataType, Dimensions, Iter};
        for (name, semantic) in [
            ("POSITION", gltf::Semantic::Positions),
            ("NORMAL", gltf::Semantic::Normals),
        ] {
            let read = primitive.get(&semantic).is_some_and(|accessor| {
                accessor.data_type() == DataType::F32
                    && accessor.dimensions() == Dimensions::Vec3
                    && opens(&accessor)
                    && Iter::<[f32; 3]>::new(accessor, data.clone()).is_some()
            });
            if !read {
                return Err(refused(
                    format!("{path}.attributes.{name}"),
                    format!("a splat core's {name} cannot be read as three floats a vertex"),
                ));
            }
        }
    }
    if !checks.is_trusted() {
        check_read_by_vertex(primitive, path)?;
    }
    let reader = primitive.reader(data.clone());
    if let Some(joints) = reader.read_joints(0) {
        let highest = joints.into_u16().flatten().max().unwrap_or(0);
        let skins = document
            .nodes()
            .filter(|node| {
                node.mesh()
                    .is_some_and(|drawn| drawn.index() == mesh.index())
            })
            .filter_map(|node| node.skin());
        for skin in skins {
            if usize::from(highest) >= skin.joints().count() {
                return Err(refused(
                    format!("{path}.attributes.JOINTS_0"),
                    format!(
                        "a primitive names joint {highest} of a skin of {} joints",
                        skin.joints().count()
                    ),
                ));
            }
        }
    }
    if let Some(indices) = reader.read_indices() {
        if indices.into_u32().any(|index| index as usize >= vertices) {
            return Err(refused(
                format!("{path}.indices"),
                format!("a primitive's indices reach past its {vertices} vertices"),
            ));
        }
    }
    Ok(())
}

/// A tool refuses joints or indices the gltf crate would panic on reading:
/// of a shape or component type their stream may not have, or that
/// [`opens`] refuses. A running product's are trusted.
fn check_read_by_vertex(
    primitive: &gltf::Primitive<'_>,
    path: &str,
) -> Result<(), ImportDiagnostic> {
    use gltf::accessor::{DataType, Dimensions};
    let readable = |accessor: &gltf::Accessor<'_>, dimensions: Dimensions, types: &[DataType]| {
        accessor.dimensions() == dimensions
            && types.contains(&accessor.data_type())
            && opens(accessor)
    };
    if primitive
        .get(&gltf::Semantic::Joints(0))
        .is_some_and(|joints| !readable(&joints, Dimensions::Vec4, &[DataType::U8, DataType::U16]))
    {
        return Err(ImportDiagnostic::error(
            ImportCode::MalformedSource,
            format!("{path}.attributes.JOINTS_0"),
            "JOINTS_0 is four unsigned bytes or shorts a vertex, with a stride that holds them",
            "write JOINTS_0 as VEC4 of UNSIGNED_BYTE or UNSIGNED_SHORT",
        ));
    }
    let types = [DataType::U8, DataType::U16, DataType::U32];
    if primitive
        .indices()
        .is_some_and(|indices| !readable(&indices, Dimensions::Scalar, &types))
    {
        return Err(ImportDiagnostic::error(
            ImportCode::MalformedSource,
            format!("{path}.indices"),
            "a primitive's indices are unsigned bytes, shorts or ints, at least one, with a stride that holds them",
            "write the indices as SCALAR of UNSIGNED_BYTE, UNSIGNED_SHORT or UNSIGNED_INT",
        ));
    }
    Ok(())
}

/// A tool refuses a skin's inverse bind matrices the gltf crate would panic
/// on reading: not 4x4 floats, or of a stream [`opens`] refuses. A running
/// product's are trusted.
fn check_inverse_binds(document: &gltf::Document) -> Result<(), ImportDiagnostic> {
    use gltf::accessor::{DataType, Dimensions};
    for skin in document.skins() {
        if skin.inverse_bind_matrices().is_some_and(|matrices| {
            matrices.dimensions() != Dimensions::Mat4
                || matrices.data_type() != DataType::F32
                || !opens(&matrices)
        }) {
            return Err(ImportDiagnostic::error(
                ImportCode::MalformedSource,
                format!("source.skins[{}].inverseBindMatrices", skin.index()),
                "a skin's inverse bind matrices are 4x4 floats, at least one, with a stride that holds them",
                "write inverseBindMatrices as MAT4 of FLOAT",
            ));
        }
    }
    Ok(())
}

/// Check a card primitive's attributes and atlases; returns the atlas's
/// texture and the albedo atlas's, if it has one.
/// texture and the albedo atlas's, if it has one. A trusted import warns of
/// what it perceives (the renderer refuses or leaves out a card primitive it
/// cannot read) and returns `None` for a primitive without a readable atlas.
fn check_card_primitive(
    document: &gltf::Document,
    primitive: &gltf::Primitive<'_>,
    path: &str,
    checks: &mut ImportMode<ImportDiagnostic>,
) -> Result<Option<(usize, Option<usize>)>, ImportDiagnostic> {
    let remedy = "write POSITION, _ROTATION, _SCALE and _TILE_ORIGIN for every card";
    let Some(positions) = primitive.get(&gltf::Semantic::Positions) else {
        checks.perceived(ImportDiagnostic::error(
            ImportCode::MalformedSource,
            format!("{path}.attributes.POSITION"),
            "a card primitive needs POSITION, its cards' centres",
            remedy,
        ))?;
        return Ok(None);
    };
    if positions.count() == 0 {
        checks.perceived(ImportDiagnostic::error(
            ImportCode::MalformedSource,
            format!("{path}.attributes.POSITION"),
            "a card primitive has no cards",
            "remove the empty primitive",
        ))?;
    }
    for name in CARD_ATTRIBUTES.iter().chain(&["GROUP", "NORMAL"]) {
        let Some(accessor) = primitive.get(&gltf::Semantic::Extras((*name).to_owned())) else {
            if matches!(*name, "GROUP" | "NORMAL") {
                continue;
            }
            checks.perceived(ImportDiagnostic::error(
                ImportCode::MalformedSource,
                format!("{path}.attributes._{name}"),
                format!("a card primitive needs _{name}"),
                remedy,
            ))?;
            continue;
        };
        if accessor.count() != positions.count() {
            checks.perceived(ImportDiagnostic::error(
                ImportCode::AttributeLengthMismatch,
                format!("{path}.attributes._{name}"),
                format!(
                    "_{name} has {} values for {} cards",
                    accessor.count(),
                    positions.count()
                ),
                "write one value of each attribute per card",
            ))?;
        }
    }
    check_groups(primitive, path, checks)?;
    // A tile is two whole numbers the renderer reads as they are.
    let tiles = primitive.get(&gltf::Semantic::Extras("TILE_ORIGIN".to_owned()));
    if tiles.is_some_and(|tiles| {
        tiles.dimensions() != gltf::accessor::Dimensions::Vec2
            || tiles.data_type() != gltf::accessor::DataType::U16
            || tiles.normalized()
            || tiles.view().is_none()
    }) {
        checks.perceived(ImportDiagnostic::error(
            ImportCode::MalformedSource,
            format!("{path}.attributes._TILE_ORIGIN"),
            "_TILE_ORIGIN is two unsigned shorts per card (VEC2, UNSIGNED_SHORT, not normalized)",
            "write each card's tile, in tiles from the atlas's top left",
        ))?;
    }
    let bbsplat = extras(primitive).and_then(|extras| extras.get("bbsplat").cloned());
    let whole = |name: &str| {
        bbsplat
            .as_ref()
            .and_then(|bbsplat| bbsplat.get(name))
            .and_then(serde_json::Value::as_u64)
    };
    if whole("tilePx").is_none_or(|pixels| pixels == 0) {
        checks.perceived(ImportDiagnostic::error(
            ImportCode::MalformedSource,
            format!("{path}.extras.bbsplat.tilePx"),
            "a card primitive needs its tiles' side in atlas pixels",
            "write extras.bbsplat.tilePx, a whole number above 0",
        ))?;
    }
    // The GLB's images are embedded (`animated_glb.rs` refuses others).
    let with_image = |index: u64| {
        document
            .textures()
            .nth(index as usize)
            .filter(|texture| texture.source().is_some())
    };
    // A lit figure's colour without its baked shading, on the same tiles.
    let albedo = match bbsplat
        .as_ref()
        .and_then(|bbsplat| bbsplat.get("albedoTexture"))
    {
        None => None,
        Some(albedo) => match albedo.as_u64().and_then(with_image) {
            Some(texture) => Some(texture.index()),
            None => {
                checks.perceived(ImportDiagnostic::error(
                    ImportCode::MalformedSource,
                    format!("{path}.extras.bbsplat.albedoTexture"),
                    "a card primitive's albedo atlas is a texture with an image",
                    "write extras.bbsplat.albedoTexture, the index of the albedo atlas's texture, or leave it out",
                ))?;
                None
            }
        },
    };
    let texture = whole("atlasTexture").and_then(with_image);
    match texture {
        Some(texture) => Ok(Some((texture.index(), albedo))),
        None => {
            checks.perceived(ImportDiagnostic::error(
                ImportCode::MalformedSource,
                format!("{path}.extras.bbsplat.atlasTexture"),
                "a card primitive names its atlas, a texture with an image",
                "write extras.bbsplat.atlasTexture, the index of the atlas's texture",
            ))?;
            Ok(None)
        }
    }
}

/// A trusted import warns of what it perceives: the renderer refuses a
/// splat primitive whose attributes it cannot read or whose counts differ.
fn check_splat_primitive<'a, 's>(
    document: &gltf::Document,
    mesh: usize,
    primitive: &'a gltf::Primitive<'a>,
    path: &str,
    data: impl Clone + Fn(gltf::Buffer<'a>) -> Option<&'s [u8]>,
    checks: &mut ImportMode<ImportDiagnostic>,
) -> Result<(), ImportDiagnostic> {
    let Some(positions) = primitive.get(&gltf::Semantic::Positions) else {
        return checks.perceived(ImportDiagnostic::error(
            ImportCode::MalformedSource,
            format!("{path}.attributes.POSITION"),
            "a splat primitive needs POSITION, its Gaussians' centres",
            "write POSITION, _ROTATION, _SCALE and _COLOR for every Gaussian",
        ));
    };
    if positions.count() == 0 {
        checks.perceived(ImportDiagnostic::error(
            ImportCode::MalformedSource,
            format!("{path}.attributes.POSITION"),
            "a splat primitive has no Gaussians",
            "remove the empty primitive",
        ))?;
    }
    for name in SPLAT_ATTRIBUTES.iter().chain(&OPTIONAL_SPLAT_ATTRIBUTES) {
        let Some(accessor) = primitive.get(&gltf::Semantic::Extras((*name).to_owned())) else {
            if OPTIONAL_SPLAT_ATTRIBUTES.contains(name) {
                continue;
            }
            checks.perceived(ImportDiagnostic::error(
                ImportCode::MalformedSource,
                format!("{path}.attributes._{name}"),
                format!("a splat primitive needs _{name}"),
                "write POSITION, _ROTATION, _SCALE and _COLOR for every Gaussian",
            ))?;
            continue;
        };
        if accessor.count() != positions.count() {
            checks.perceived(ImportDiagnostic::error(
                ImportCode::AttributeLengthMismatch,
                format!("{path}.attributes._{name}"),
                format!(
                    "_{name} has {} values for {} Gaussians",
                    accessor.count(),
                    positions.count()
                ),
                "write one value of each attribute per Gaussian",
            ))?;
        }
    }
    check_color_sets(document, mesh, primitive, path, data, checks)?;
    check_groups(primitive, path, checks)
}

/// The number `n` of a `_COLOR_n` or `_ALBEDO_n` attribute, whose name is
/// without the underscore (`COLOR_n`). The renderer looks a set up by its
/// plain decimal number, so one spelled otherwise (`01`, `+1`) is 0, which
/// is no set.
fn color_set_number(name: &str) -> Option<u32> {
    let number = name
        .strip_prefix("COLOR_")
        .or_else(|| name.strip_prefix("ALBEDO_"))?;
    let digits = number.strip_prefix('+').unwrap_or(number);
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let set = number.parse::<u32>().unwrap_or(0);
    Some(if set.to_string() == number { set } else { 0 })
}

/// What a colour set's stream holds, read as the renderer reads one
/// (`render-wgpu` `glb.rs` `decode_splats`, which draws the base colours for
/// a set it cannot read).
enum ColorStream {
    /// This many values, and whether they are encoded as the base's are.
    Values { count: usize, as_base: bool },
    /// Not a VEC4 of floats or normalized unsigned bytes or shorts.
    NotColors,
    /// The document or its BIN chunk does not hold what it declares.
    Unreadable,
}

/// `base` is the base's stream it stands for, which the base may not have.
fn color_stream<'a, 's>(
    primitive: &'a gltf::Primitive<'a>,
    semantic: &gltf::Semantic,
    base: &gltf::Semantic,
    data: impl Clone + Fn(gltf::Buffer<'a>) -> Option<&'s [u8]>,
) -> ColorStream {
    use gltf::accessor::{DataType, Dimensions, Iter};
    let read = || {
        let accessor = primitive.get(semantic)?;
        if accessor.dimensions() != Dimensions::Vec4 {
            return Some(ColorStream::NotColors);
        }
        if !opens(&accessor) {
            return None;
        }
        let encoding = accessor.data_type();
        let count = match (encoding, accessor.normalized()) {
            (DataType::F32, _) => Iter::<[f32; 4]>::new(accessor, data)?.count(),
            (DataType::U8, true) => Iter::<[u8; 4]>::new(accessor, data)?.count(),
            (DataType::U16, true) => Iter::<[u16; 4]>::new(accessor, data)?.count(),
            _ => return Some(ColorStream::NotColors),
        };
        let as_base = primitive
            .get(base)
            .is_none_or(|base| base.data_type() == encoding);
        Some(ColorStream::Values { count, as_base })
    };
    // A trusted document is not validated, and the gltf crate panics on an
    // index or a type that does not exist.
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(read))
        .ok()
        .flatten()
        .unwrap_or(ColorStream::Unreadable)
}

/// A primitive's attribute names, without the accessors they name.
fn attribute_names(
    document: &gltf::Document,
    mesh: usize,
    primitive: usize,
) -> impl Iterator<Item = &gltf::Semantic> {
    document.as_json().meshes[mesh].primitives[primitive]
        .attributes
        .keys()
        .filter_map(|name| match name {
            gltf::json::validation::Checked::Valid(name) => Some(name),
            gltf::json::validation::Checked::Invalid => None,
        })
}

/// How many colour sets a GLB's Gaussians carry past their base colours:
/// `_COLOR_1` and on, while there is a next, the most any primitive has.
pub(crate) fn color_sets(document: &gltf::Document) -> u32 {
    document
        .meshes()
        .flat_map(|mesh| {
            mesh.primitives()
                .filter(|primitive| is_splat_primitive(primitive) && !is_card_primitive(primitive))
                .map(|primitive| primitive_color_sets(document, mesh.index(), primitive.index()))
                .collect::<Vec<_>>()
        })
        .max()
        .unwrap_or(0)
}

fn primitive_color_sets(document: &gltf::Document, mesh: usize, primitive: usize) -> u32 {
    (1u32..)
        .take_while(|set| {
            let name = gltf::Semantic::Extras(format!("COLOR_{set}"));
            attribute_names(document, mesh, primitive).any(|semantic| *semantic == name)
        })
        .count() as u32
}

/// Colour sets are numbered from 1 without a gap, each with a `_COLOR_n`
/// and, if it has one, an `_ALBEDO_n`, one value per Gaussian encoded as the
/// base's. The renderer leaves out a set it cannot read and every set past a
/// gap: their instances draw the base colours.
fn check_color_sets<'a, 's>(
    document: &gltf::Document,
    mesh: usize,
    primitive: &'a gltf::Primitive<'a>,
    path: &str,
    data: impl Clone + Fn(gltf::Buffer<'a>) -> Option<&'s [u8]>,
    checks: &mut ImportMode<ImportDiagnostic>,
) -> Result<(), ImportDiagnostic> {
    let sets = primitive_color_sets(document, mesh, primitive.index());
    let gaussians = primitive
        .get(&gltf::Semantic::Positions)
        .map_or(0, |positions| positions.count());
    for semantic in attribute_names(document, mesh, primitive.index()) {
        let gltf::Semantic::Extras(name) = semantic else {
            continue;
        };
        let Some(set) = color_set_number(name) else {
            continue;
        };
        let locus = format!("{path}.attributes._{name}");
        if set == 0 || set > sets {
            checks.perceived(ImportDiagnostic::error(
                ImportCode::MalformedSource,
                locus,
                format!("_{name} is in no colour set: sets are _COLOR_1, _COLOR_2 and on without a gap, each with its _COLOR_n"),
                "number the colour sets from 1 without a gap and write _COLOR_n for each",
            ))?;
            continue;
        }
        let base = if name.starts_with("COLOR_") {
            "COLOR"
        } else {
            "ALBEDO"
        };
        let base_semantic = gltf::Semantic::Extras(base.to_owned());
        let (code, message, remedy) = match color_stream(primitive, semantic, &base_semantic, data.clone()) {
            ColorStream::Values { count, .. } if count != gaussians => (
                ImportCode::AttributeLengthMismatch,
                format!("_{name} has {count} values for {gaussians} Gaussians"),
                "write one value of each attribute per Gaussian",
            ),
            ColorStream::NotColors => (
                ImportCode::MalformedSource,
                format!("_{name} is a VEC4 of floats or normalized unsigned bytes or shorts per Gaussian"),
                "write each colour set's streams encoded as _COLOR and _ALBEDO",
            ),
            ColorStream::Values { as_base: true, .. } => continue,
            ColorStream::Values { as_base: false, .. } => (
                ImportCode::MalformedSource,
                format!("_{name} is not encoded as the base's _{base}"),
                "write each colour set's streams encoded as _COLOR and _ALBEDO",
            ),
            ColorStream::Unreadable => (
                ImportCode::MalformedSource,
                format!("_{name} cannot be read: its accessor and buffer view do not hold its values"),
                "write a value for every Gaussian in the BIN chunk",
            ),
        };
        checks.perceived(ImportDiagnostic::error(code, locus, message, remedy))?;
    }
    Ok(())
}

/// A group is a byte the renderer reads as it is.
fn check_groups(
    primitive: &gltf::Primitive<'_>,
    path: &str,
    checks: &mut ImportMode<ImportDiagnostic>,
) -> Result<(), ImportDiagnostic> {
    if let Some(groups) = primitive.get(&gltf::Semantic::Extras("GROUP".to_owned())) {
        if groups.dimensions() != gltf::accessor::Dimensions::Scalar
            || groups.data_type() != gltf::accessor::DataType::U8
            || groups.view().is_none()
        {
            checks.perceived(ImportDiagnostic::error(
                ImportCode::MalformedSource,
                format!("{path}.attributes._GROUP"),
                "_GROUP is one unsigned byte per splat (SCALAR, UNSIGNED_BYTE)",
                "write each splat's group, 0 for none, as an unsigned byte",
            ))?;
        }
    }
    Ok(())
}

/// Attributes a splat primitive may carry: for lighting, `_NORMAL`, each
/// Gaussian's surface normal, and `_ALBEDO`, its colour without baked
/// shading; and `_GROUP`, the group a product may tint it by.
const OPTIONAL_SPLAT_ATTRIBUTES: [&str; 3] = ["NORMAL", "ALBEDO", "GROUP"];

const IDENTITY: [f64; 16] = [
    1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
];

fn parents(document: &gltf::Document) -> Vec<Option<usize>> {
    let mut parents = vec![None; document.nodes().count()];
    for node in document.nodes() {
        for child in node.children() {
            parents[child.index()] = Some(node.index());
        }
    }
    parents
}

/// A node's transform to the scene's space at rest, column-major.
fn model_matrix(document: &gltf::Document, parents: &[Option<usize>], node: usize) -> [f64; 16] {
    let mut matrix = IDENTITY;
    let mut current = Some(node);
    // Guard against a malformed cycle: no chain is longer than the nodes.
    let mut steps = parents.len();
    while let (Some(index), true) = (current, steps > 0) {
        steps -= 1;
        let local = document
            .nodes()
            .nth(index)
            .map(|node| node.transform().matrix())
            .unwrap_or([
                [1.0, 0.0, 0.0, 0.0],
                [0.0, 1.0, 0.0, 0.0],
                [0.0, 0.0, 1.0, 0.0],
                [0.0, 0.0, 0.0, 1.0],
            ]);
        let local: Vec<f64> = local.iter().flatten().map(|v| f64::from(*v)).collect();
        matrix = multiply(local.as_slice().try_into().expect("16 values"), &matrix);
        current = parents[index];
    }
    matrix
}

/// `a · b`, column-major.
fn multiply(a: &[f64; 16], b: &[f64; 16]) -> [f64; 16] {
    let mut out = [0.0; 16];
    for column in 0..4 {
        for row in 0..4 {
            out[column * 4 + row] = (0..4).map(|k| a[k * 4 + row] * b[column * 4 + k]).sum();
        }
    }
    out
}

fn transform_point(matrix: &[f64; 16], point: [f64; 3]) -> [f64; 3] {
    let mut out = [0.0; 3];
    for (row, value) in out.iter_mut().enumerate() {
        *value = matrix[row] * point[0]
            + matrix[4 + row] * point[1]
            + matrix[8 + row] * point[2]
            + matrix[12 + row];
    }
    out
}

fn max_axis_scale(matrix: &[f64; 16]) -> f64 {
    (0..3)
        .map(|column| {
            (0..3)
                .map(|row| matrix[column * 4 + row].powi(2))
                .sum::<f64>()
                .sqrt()
        })
        .fold(0.0, f64::max)
}

/// An accessor of `N` components as `f64`: floats as they are, normalized
/// integers mapped to [0, 1] or [−1, 1]. A trusted import warns of an
/// accessor it cannot read so (`None`, not measured).
fn floats<'a, 's, const N: usize>(
    accessor: gltf::Accessor<'a>,
    data: impl Clone + Fn(gltf::Buffer<'a>) -> Option<&'s [u8]>,
    checks: &mut ImportMode<ImportDiagnostic>,
) -> Result<Option<Vec<[f64; N]>>, ImportDiagnostic>
where
    [f32; N]: gltf::accessor::Item,
    [u8; N]: gltf::accessor::Item,
    [u16; N]: gltf::accessor::Item,
    [i8; N]: gltf::accessor::Item,
    [i16; N]: gltf::accessor::Item,
{
    use gltf::accessor::{DataType, Iter};
    let index = accessor.index();
    let path = format!("source.accessors[{index}]");
    let refused = |message: String| {
        ImportDiagnostic::error(
            ImportCode::MalformedSource,
            path.clone(),
            message,
            "write splat attributes as floats or normalized integers in the BIN chunk",
        )
    };
    if accessor.dimensions().multiplicity() != N {
        checks.perceived(refused(format!("accessor {index} is not {N} components")))?;
        return Ok(None);
    }
    if !checks.is_trusted() && !opens(&accessor) {
        return Err(refused(format!(
            "accessor {index} has no values to read, or a stride shorter than its element"
        )));
    }
    let normalized = accessor.normalized();
    let missing = || refused(format!("accessor {index} has no data"));
    let values = || -> Result<Vec<[f64; N]>, ImportDiagnostic> {
        Ok(match accessor.data_type() {
            DataType::F32 => Iter::<[f32; N]>::new(accessor, data)
                .ok_or_else(missing)?
                .map(|value| value.map(f64::from))
                .collect(),
            DataType::U8 if normalized => Iter::<[u8; N]>::new(accessor, data)
                .ok_or_else(missing)?
                .map(|value| value.map(|c| f64::from(c) / 255.0))
                .collect(),
            DataType::U16 if normalized => Iter::<[u16; N]>::new(accessor, data)
                .ok_or_else(missing)?
                .map(|value| value.map(|c| f64::from(c) / 65535.0))
                .collect(),
            DataType::I8 if normalized => Iter::<[i8; N]>::new(accessor, data)
                .ok_or_else(missing)?
                .map(|value| value.map(|c| (f64::from(c) / 127.0).max(-1.0)))
                .collect(),
            DataType::I16 if normalized => Iter::<[i16; N]>::new(accessor, data)
                .ok_or_else(missing)?
                .map(|value| value.map(|c| (f64::from(c) / 32767.0).max(-1.0)))
                .collect(),
            other => {
                return Err(refused(format!(
                    "accessor {index} is {other:?}{}, not a float or normalized integer",
                    if normalized { " normalized" } else { "" }
                )))
            }
        })
    };
    match values() {
        Ok(values) => Ok(Some(values)),
        Err(diagnostic) => {
            checks.perceived(diagnostic)?;
            Ok(None)
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{import_animated_glb_asset, ImportCode, ImportContext, SourceUri};

    /// A GLB of two Gaussians, its primitive's attributes edited by `edit`
    /// and the document by `extra`.
    fn glb(
        edit: impl FnOnce(&mut serde_json::Value),
        extra: impl FnOnce(&mut serde_json::Value),
    ) -> Vec<u8> {
        let floats = |values: &[f32]| {
            values
                .iter()
                .flat_map(|v| v.to_le_bytes())
                .collect::<Vec<u8>>()
        };
        let mut bin = floats(&[0.0, 1.0, 0.0, 0.2, 1.1, 0.0]);
        bin.extend(floats(&[0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0]));
        bin.extend(floats(&[0.05; 6]));
        bin.extend([200, 100, 50, 255, 50, 100, 200, 255]);
        bin.extend(core_bytes());
        let view = |offset: usize, length: usize| serde_json::json!({"buffer": 0, "byteOffset": offset, "byteLength": length});
        let mut attributes =
            serde_json::json!({"POSITION": 0, "_ROTATION": 1, "_SCALE": 2, "_COLOR": 3});
        edit(&mut attributes);
        let mut document = serde_json::json!({
            "asset": {"version": "2.0"},
            "scene": 0,
            "scenes": [{"nodes": [0]}],
            "nodes": [{"name": "body", "mesh": 0, "translation": [0.0, 0.0, 2.0]}],
            "meshes": [{"primitives": [{"mode": 0, "attributes": attributes}]}],
            "accessors": [
                {"bufferView": 0, "componentType": 5126, "count": 2, "type": "VEC3",
                 "min": [0.0, 1.0, 0.0], "max": [0.2, 1.1, 0.0]},
                {"bufferView": 1, "componentType": 5126, "count": 2, "type": "VEC4"},
                {"bufferView": 2, "componentType": 5126, "count": 2, "type": "VEC3"},
                {"bufferView": 3, "componentType": 5121, "normalized": true, "count": 2,
                 "type": "VEC4"},
            ],
            "bufferViews": [view(0, 24), view(24, 32), view(56, 24), view(80, 8)],
            "buffers": [{"byteLength": bin.len()}],
        });
        extra(&mut document);
        let mut json = serde_json::to_vec(&document).unwrap();
        json.resize(json.len().div_ceil(4) * 4, b' ');
        let mut out = Vec::new();
        out.extend_from_slice(b"glTF");
        out.extend_from_slice(&2u32.to_le_bytes());
        out.extend_from_slice(&((28 + json.len() + bin.len()) as u32).to_le_bytes());
        out.extend_from_slice(&(json.len() as u32).to_le_bytes());
        out.extend_from_slice(b"JSON");
        out.extend_from_slice(&json);
        out.extend_from_slice(&(bin.len() as u32).to_le_bytes());
        out.extend_from_slice(b"BIN\0");
        out.extend_from_slice(&bin);
        out
    }

    fn import(bytes: &[u8]) -> crate::AnimatedGlbImportOutcome {
        import_animated_glb_asset(
            &SourceUri::RelativePath("splats.glb".to_owned()),
            bytes,
            &ImportContext::default(),
        )
    }

    #[test]
    fn a_splat_glb_is_admitted_with_its_gaussians_bounds_in_model_space() {
        let outcome = import(&glb(|_| {}, |_| {}));
        let assets = outcome
            .assets
            .unwrap_or_else(|| panic!("admitted: {:?}", outcome.diagnostics));
        let bounds = assets.animated_mesh.bounds;
        // Centres to three standard deviations, moved by the node.
        assert_eq!(
            bounds.min.map(|v| (v * 1000.0).round()),
            [-150.0, 850.0, 1850.0]
        );
        assert_eq!(
            bounds.max.map(|v| (v * 1000.0).round()),
            [350.0, 1250.0, 2150.0]
        );
        assert!(assets.animated_mesh.clips.is_empty());
    }

    #[test]
    fn a_splat_primitive_without_its_colours_is_refused() {
        let outcome = import(&glb(
            |attributes| {
                attributes.as_object_mut().unwrap().remove("_COLOR");
            },
            |_| {},
        ));
        assert!(outcome.assets.is_none());
        assert!(outcome
            .diagnostics
            .iter()
            .any(|d| d.code == ImportCode::MalformedSource && d.message.contains("_COLOR")));
    }

    /// `_NORMAL` is optional, and when written has one value per Gaussian.
    #[test]
    fn a_splat_normal_stream_is_admitted_and_its_count_checked() {
        let with = import(&glb(
            |attributes| attributes["_NORMAL"] = serde_json::json!(2),
            |_| {},
        ));
        assert!(with.assets.is_some(), "{:?}", with.diagnostics);
        let short = import(&glb(
            |attributes| attributes["_NORMAL"] = serde_json::json!(4),
            |document| {
                document["accessors"]
                    .as_array_mut()
                    .unwrap()
                    .push(serde_json::json!(
                        {"bufferView": 2, "componentType": 5126, "count": 1, "type": "VEC3"}
                    ));
            },
        ));
        assert!(short.assets.is_none());
        assert!(short.diagnostics.iter().any(|d| {
            d.code == ImportCode::AttributeLengthMismatch && d.message.contains("_NORMAL")
        }));
    }

    /// `_GROUP` is optional, one unsigned byte per Gaussian: a float or
    /// vector group, or a short one, is refused.
    #[test]
    fn a_splat_group_stream_is_admitted_and_malformed_ones_refused() {
        // The colours' two bytes 0 and 1 read as groups.
        let group = |accessor: serde_json::Value| {
            import(&glb(
                |attributes| attributes["_GROUP"] = serde_json::json!(4),
                move |document| document["accessors"].as_array_mut().unwrap().push(accessor),
            ))
        };
        let with = group(serde_json::json!(
            {"bufferView": 3, "componentType": 5121, "count": 2, "type": "SCALAR"}
        ));
        assert!(with.assets.is_some(), "{:?}", with.diagnostics);
        for (accessor, code) in [
            (
                serde_json::json!({"bufferView": 2, "componentType": 5126, "count": 2, "type": "SCALAR"}),
                ImportCode::MalformedSource,
            ),
            (
                serde_json::json!({"bufferView": 3, "componentType": 5121, "count": 2, "type": "VEC2"}),
                ImportCode::MalformedSource,
            ),
            (
                serde_json::json!({"bufferView": 3, "componentType": 5121, "count": 1, "type": "SCALAR"}),
                ImportCode::AttributeLengthMismatch,
            ),
        ] {
            let refused = group(accessor.clone());
            assert!(refused.assets.is_none(), "{accessor}");
            assert!(
                refused
                    .diagnostics
                    .iter()
                    .any(|d| d.code == code && d.message.contains("_GROUP")),
                "{accessor}: {:?}",
                refused.diagnostics
            );
        }
    }

    /// Colour sets are counted, and a tool refuses one past a gap, without
    /// its colour, short, or of another type; a trusted import admits it and
    /// counts up to the gap.
    #[test]
    fn splat_colour_sets_are_counted_and_malformed_ones_refused() {
        let source = |names: &[(&str, u32)]| {
            glb(
                |attributes| {
                    for (name, accessor) in names {
                        attributes[*name] = serde_json::json!(accessor);
                    }
                },
                |document| {
                    let accessors = document["accessors"].as_array_mut().unwrap();
                    accessors.push(serde_json::json!({"bufferView": 3, "componentType": 5121,
                        "normalized": true, "count": 1, "type": "VEC4"}));
                    accessors.push(serde_json::json!({"bufferView": 2, "componentType": 5126,
                        "count": 2, "type": "VEC3"}));
                    // Four values a Gaussian that are not a colour's: a
                    // matrix, and types the renderer does not read.
                    for (component, normalized, shape) in [
                        (5126, false, "MAT2"),
                        (5125, true, "VEC4"),
                        (5120, true, "VEC4"),
                    ] {
                        accessors.push(serde_json::json!({"bufferView": 1,
                            "componentType": component, "normalized": normalized,
                            "count": 2, "type": shape}));
                    }
                },
            )
        };
        let sets = |outcome: crate::AnimatedGlbImportOutcome| {
            let assets = outcome.assets;
            assets
                .unwrap_or_else(|| panic!("{:?}", outcome.diagnostics))
                .animated_mesh
                .splat_color_sets
        };
        assert_eq!(sets(import(&source(&[]))), 0);
        let whole = [("_COLOR_1", 3), ("_ALBEDO_1", 3), ("_COLOR_2", 3)];
        assert_eq!(sets(import(&source(&whole))), 2);
        for (names, named, code) in [
            (
                [("_COLOR_1", 3), ("_COLOR_3", 3)],
                "_COLOR_3",
                ImportCode::MalformedSource,
            ),
            (
                [("_COLOR_1", 3), ("_ALBEDO_2", 3)],
                "_ALBEDO_2",
                ImportCode::MalformedSource,
            ),
            (
                [("_COLOR_1", 3), ("_COLOR_2", 4)],
                "_COLOR_2",
                ImportCode::AttributeLengthMismatch,
            ),
            (
                [("_COLOR_1", 3), ("_ALBEDO_1", 5)],
                "_ALBEDO_1",
                ImportCode::MalformedSource,
            ),
            (
                [("_COLOR_1", 6), ("_COLOR_2", 3)],
                "_COLOR_1",
                ImportCode::MalformedSource,
            ),
            (
                [("_COLOR_1", 7), ("_COLOR_2", 3)],
                "_COLOR_1",
                ImportCode::MalformedSource,
            ),
            (
                [("_COLOR_1", 8), ("_COLOR_2", 3)],
                "_COLOR_1",
                ImportCode::MalformedSource,
            ),
        ] {
            let refused = import(&source(&names));
            assert!(refused.assets.is_none(), "{named}");
            assert!(
                refused
                    .diagnostics
                    .iter()
                    .any(|d| d.code == code && d.message.contains(named)),
                "{named}: {:?}",
                refused.diagnostics
            );
        }
    }

    /// A set's number is spelled as the renderer looks it up: any other
    /// spelling is refused by a tool and warned of by a running product.
    #[test]
    fn a_colour_set_number_spelled_otherwise_is_refused_or_warned_of() {
        for name in ["_ALBEDO_01", "_ALBEDO_+1", "_COLOR_02", "_COLOR_4294967297"] {
            let bytes = glb(
                |attributes| {
                    attributes["_COLOR_1"] = serde_json::json!(3);
                    attributes[name] = serde_json::json!(3);
                },
                |_| {},
            );
            let names = |outcome: &crate::AnimatedGlbImportOutcome| {
                outcome
                    .diagnostics
                    .iter()
                    .filter(|d| d.message.contains(name))
                    .count()
            };
            let refused = import(&bytes);
            assert!(refused.assets.is_none(), "{name}");
            assert_eq!(names(&refused), 1, "{name}: {:?}", refused.diagnostics);
            let trusted = import_trusted(&bytes);
            assert_eq!(names(&trusted), 1, "{name}: {:?}", trusted.diagnostics);
            let assets = trusted.assets.unwrap_or_else(|| panic!("{name}"));
            assert_eq!(assets.animated_mesh.splat_color_sets, 1, "{name}");
        }
    }

    /// A set whose stream cannot be read is refused by a tool and warned of
    /// by a running product, which keeps the figure and its other sets.
    #[test]
    fn an_unreadable_colour_set_is_refused_or_warned_of() {
        let source = |accessor: serde_json::Value, set: u32| {
            glb(
                |attributes| {
                    attributes["_COLOR_1"] = serde_json::json!(set);
                    attributes["_COLOR_2"] = serde_json::json!(3);
                },
                |document| {
                    let views = document["bufferViews"].as_array_mut().unwrap();
                    let mut short = views[3].clone();
                    short["byteLength"] = serde_json::json!(4);
                    views.push(short);
                    document["accessors"].as_array_mut().unwrap().push(accessor);
                },
            )
        };
        let short = serde_json::json!({"bufferView": 4, "componentType": 5121,
            "normalized": true, "count": 2, "type": "VEC4"});
        let shapeless = serde_json::json!({"bufferView": 3, "componentType": 5121,
            "normalized": true, "count": 2, "type": "VEC5"});
        for (name, bytes) in [
            ("short view", source(short.clone(), 4)),
            ("no such type", source(shapeless, 4)),
            ("no such accessor", source(short, 99)),
        ] {
            assert!(import(&bytes).assets.is_none(), "{name}");
            let trusted = import_trusted(&bytes);
            let named = |outcome: &crate::AnimatedGlbImportOutcome| {
                outcome
                    .diagnostics
                    .iter()
                    .filter(|d| d.message.contains("_COLOR_1"))
                    .count()
            };
            assert_eq!(named(&trusted), 1, "{name}: {:?}", trusted.diagnostics);
            let assets = trusted.assets.unwrap_or_else(|| panic!("{name}"));
            assert_eq!(assets.animated_mesh.splat_color_sets, 2, "{name}");
        }
    }

    /// A set's streams are encoded as the base's they stand for, where it
    /// has one. A tool refuses another encoding; a running product warns of
    /// it and has the set, which the renderer reads either way.
    #[test]
    fn a_colour_set_encoded_unlike_its_base_is_refused_or_warned_of() {
        // Accessor 1 is floats and 3 unsigned bytes.
        for (base, set, named) in [
            (
                &[("_COLOR", 3)][..],
                &[("_COLOR_1", 1)][..],
                Some("_COLOR_1"),
            ),
            (&[("_COLOR", 1)], &[("_COLOR_1", 3)], Some("_COLOR_1")),
            (
                &[("_COLOR", 3), ("_ALBEDO", 3)],
                &[("_COLOR_1", 3), ("_ALBEDO_1", 1)],
                Some("_ALBEDO_1"),
            ),
            (
                &[("_COLOR", 3), ("_ALBEDO", 1)],
                &[("_COLOR_1", 3), ("_ALBEDO_1", 1)],
                None,
            ),
            // The base has no albedo to differ from.
            (&[("_COLOR", 3)], &[("_COLOR_1", 3), ("_ALBEDO_1", 1)], None),
        ] {
            let bytes = glb(
                |attributes| {
                    for (name, accessor) in base.iter().chain(set) {
                        attributes[*name] = serde_json::json!(accessor);
                    }
                },
                |_| {},
            );
            let case = format!("{base:?} {set:?}");
            let refused = import(&bytes);
            assert_eq!(refused.assets.is_none(), named.is_some(), "{case}");
            let trusted = import_trusted(&bytes);
            for outcome in [&refused, &trusted] {
                let faults: Vec<_> = outcome
                    .diagnostics
                    .iter()
                    .filter(|d| d.message.contains("encoded"))
                    .collect();
                assert_eq!(faults.len(), usize::from(named.is_some()), "{case}");
                if let Some(named) = named {
                    assert!(faults[0].message.contains(named), "{case}: {faults:?}");
                }
            }
            let assets = trusted.assets.expect("admitted");
            assert_eq!(assets.animated_mesh.splat_color_sets, 1, "{case}");
        }
    }

    /// A tool reads a float set's values and refuses one that is not finite,
    /// which would draw as 0. A running product reads none of them.
    #[test]
    fn a_colour_set_with_a_non_finite_value_is_refused_by_a_tool() {
        for name in ["_COLOR_1", "_ALBEDO_1"] {
            let mut bytes = glb(
                |attributes| {
                    // Floats, as the base is: the rotations read as colours.
                    for stream in ["_COLOR", "_ALBEDO", "_COLOR_1", "_COLOR_2"] {
                        attributes[stream] = serde_json::json!(1);
                    }
                    attributes[name] = serde_json::json!(4);
                },
                |document| {
                    // The core's colours, two float VEC4 read as a set's.
                    document["bufferViews"].as_array_mut().unwrap().push(
                        serde_json::json!({"buffer": 0, "byteOffset": 160, "byteLength": 32}),
                    );
                    document["accessors"]
                        .as_array_mut()
                        .unwrap()
                        .push(serde_json::json!({"bufferView": 4, "componentType": 5126,
                            "count": 2, "type": "VEC4"}));
                },
            );
            let finite = import(&bytes);
            assert!(finite.assets.is_some(), "{name}: {:?}", finite.diagnostics);
            // The first one's alpha.
            let alpha = bytes.len() - core_bytes().len() + 72 + 12;
            assert_eq!(bytes[alpha..alpha + 4], 0.5f32.to_le_bytes());
            for value in [f32::NAN, f32::INFINITY] {
                bytes[alpha..alpha + 4].copy_from_slice(&value.to_le_bytes());
                let refused = import(&bytes);
                assert!(refused.assets.is_none(), "{name} {value}");
                assert!(
                    refused
                        .diagnostics
                        .iter()
                        .any(|d| d.code == ImportCode::NonFiniteValue && d.message.contains(name)),
                    "{name} {value}: {:?}",
                    refused.diagnostics
                );
                let trusted = import_trusted(&bytes);
                let assets = trusted.assets.expect("admitted");
                assert_eq!(assets.animated_mesh.splat_color_sets, 2, "{name} {value}");
            }
        }
    }

    #[test]
    fn triangles_beside_splats_and_embedded_clips_are_refused() {
        let triangles = import(&glb(
            |_| {},
            |document| {
                document["meshes"][0]["primitives"]
                    .as_array_mut()
                    .unwrap()
                    .push(serde_json::json!({"attributes": {"POSITION": 0}}));
            },
        ));
        assert!(triangles.assets.is_none());
        assert!(triangles
            .diagnostics
            .iter()
            .any(|d| d.code == ImportCode::UnsupportedFeature));
        let clips = import(&glb(
            |_| {},
            |document| {
                document["animations"] =
                    serde_json::json!([{"name": "idle", "channels": [], "samplers": []}]);
            },
        ));
        assert!(clips.assets.is_none());
    }

    /// A core's bytes, appended to a test GLB's BIN chunk: three vertices'
    /// positions, normals and linear colours (floats), joints and weights
    /// (bytes, joint 0 whole) and three u32 indices; then [`SPARE`] bytes of
    /// floats no stream reads.
    fn core_bytes() -> Vec<u8> {
        let floats = |values: &[f32]| {
            values
                .iter()
                .flat_map(|v| v.to_le_bytes())
                .collect::<Vec<u8>>()
        };
        let mut bytes = floats(&[0.0, 1.0, 0.0, 0.1, 1.0, 0.0, 0.0, 1.1, 0.0]);
        bytes.extend(floats(&[0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0]));
        bytes.extend(floats(&[0.5; 12]));
        bytes.extend([0u8; 12]);
        bytes.extend([255u8, 0, 0, 0, 255, 0, 0, 0, 255, 0, 0, 0]);
        bytes.extend([0u32, 1, 2].iter().flat_map(|v| v.to_le_bytes()));
        bytes.extend(floats(&[0.5; SPARE / 4]));
        bytes
    }

    /// The bytes a test GLB's BIN chunk ends with for [`spare_stream`], a
    /// matrix's.
    const SPARE: usize = 64;

    /// An accessor of `count` floats-by-`kind` over the spare bytes.
    fn spare_stream(document: &mut serde_json::Value, count: usize, kind: &str) -> usize {
        let end = document["buffers"][0]["byteLength"].as_u64().unwrap() as usize;
        let views = document["bufferViews"].as_array_mut().unwrap();
        views.push(serde_json::json!(
            {"buffer": 0, "byteOffset": end - SPARE, "byteLength": SPARE}
        ));
        let view = views.len() - 1;
        let width = if kind == "MAT4" {
            16
        } else {
            kind[3..].parse().unwrap()
        };
        let accessors = document["accessors"].as_array_mut().unwrap();
        accessors.push(
            serde_json::json!({"bufferView": view, "componentType": 5126,
            "count": count, "type": kind, "min": vec![0.5; width], "max": vec![0.5; width]}),
        );
        accessors.len() - 1
    }

    /// A tool refuses a core with vertices whose positions or normals cannot
    /// be read: the renderer would leave the core out, or draw it with +Y
    /// normals. A running product does not stop on it.
    #[test]
    fn a_core_whose_positions_or_normals_cannot_be_read_is_refused_by_a_tool() {
        for (name, stream) in [("POSITION", 0), ("NORMAL", 1)] {
            for (case, member, value) in [
                ("a short view", "byteLength", 24),
                ("a short stride", "byteStride", 4),
            ] {
                let bytes = glb(
                    |_| {},
                    |document| {
                        let view = document["bufferViews"].as_array().unwrap().len() + stream;
                        add_core(document, 88, false, |_| {});
                        document["bufferViews"][view][member] = serde_json::json!(value);
                    },
                );
                let refused = import(&bytes);
                assert!(refused.assets.is_none(), "{name}, {case}");
                assert!(
                    refused
                        .diagnostics
                        .iter()
                        .any(|d| d.is_error() && d.message.contains(name)),
                    "{name}, {case}: {:?}",
                    refused.diagnostics
                );
                if member == "byteLength" {
                    let trusted = import_trusted(&bytes);
                    assert!(
                        trusted.assets.is_some(),
                        "{name}: {:?}",
                        trusted.diagnostics
                    );
                }
            }
        }
    }

    /// A stream the renderer does not read does not stop a tool, whatever it
    /// holds.
    #[test]
    fn a_stream_the_renderer_does_not_read_may_hold_any_value() {
        for (primitive, name, kind) in [
            (0, "COLOR_0", "VEC4"),
            (0, "TEXCOORD_0", "VEC2"),
            (0, "_OTHER", "VEC4"),
            (1, "TEXCOORD_2", "VEC2"),
            (1, "COLOR_1", "VEC4"),
            (1, "_NORMAL", "VEC3"),
            (1, "targets", "VEC3"),
        ] {
            let mut bytes = glb(
                |_| {},
                |document| {
                    add_core(document, 88, false, |_| {});
                    let stream = spare_stream(document, 2 + primitive, kind);
                    let drawn = &mut document["meshes"][0]["primitives"][primitive];
                    if name == "targets" {
                        drawn[name] = serde_json::json!([{"NORMAL": stream}]);
                    } else {
                        drawn["attributes"][name] = serde_json::json!(stream);
                    }
                },
            );
            let first = bytes.len() - SPARE;
            bytes[first..first + 4].copy_from_slice(&f32::NAN.to_le_bytes());
            let outcome = import(&bytes);
            assert!(
                outcome.assets.is_some(),
                "{primitive} {name}: {:?}",
                outcome.diagnostics
            );
        }
    }

    /// A colour set whose stride is shorter than a colour is reported as one
    /// that cannot be read, in a tool and in a running product.
    #[test]
    fn a_colour_set_with_a_short_stride_is_reported() {
        let bytes = glb(
            |_| {},
            |document| {
                let base = spare_stream(document, 2, "VEC4");
                let set = spare_stream(document, 2, "VEC4");
                let view = document["accessors"][set]["bufferView"].as_u64().unwrap();
                document["bufferViews"][view as usize]["byteStride"] = serde_json::json!(12);
                let attributes = &mut document["meshes"][0]["primitives"][0]["attributes"];
                attributes["_COLOR"] = serde_json::json!(base);
                attributes["_COLOR_1"] = serde_json::json!(set);
            },
        );
        for (outcome, admitted) in [(import(&bytes), false), (import_trusted(&bytes), true)] {
            assert_eq!(outcome.assets.is_some(), admitted);
            assert!(
                outcome
                    .diagnostics
                    .iter()
                    .any(|d| d.message.contains("_COLOR_1 cannot be read")),
                "{:?}",
                outcome.diagnostics
            );
        }
    }

    /// A stream the gltf crate cannot read is not looked at for its values,
    /// so it stops neither a tool nor a running product here: one of no
    /// values, a sparse one that replaces none and a stride shorter than its
    /// element.
    #[test]
    fn a_stream_without_values_to_read_is_not_looked_at_for_finite_ones() {
        let add = |document: &mut serde_json::Value, extras: serde_json::Value| {
            let none = spare_stream(document, 0, "VEC3");
            let primitives = document["meshes"][0]["primitives"].as_array_mut().unwrap();
            primitives.push(serde_json::json!(
                {"mode": 4, "attributes": {"POSITION": none}, "extras": extras}
            ));
        };
        // The Gaussians' normals over the spare bytes, and their view.
        let normals = |document: &mut serde_json::Value| {
            let stream = spare_stream(document, 2, "VEC3");
            document["meshes"][0]["primitives"][0]["attributes"]["_NORMAL"] =
                serde_json::json!(stream);
            let view = document["accessors"][stream]["bufferView"].as_u64();
            (stream, view.unwrap() as usize)
        };
        let sparse = |document: &mut serde_json::Value, count: usize| {
            let (stream, view) = normals(document);
            document["accessors"][stream]["sparse"] = serde_json::json!({
                "count": count,
                "indices": {"bufferView": view, "componentType": 5121},
                "values": {"bufferView": view},
            });
            view
        };
        let cases = [
            (
                "an empty core",
                glb(|_| {}, |d| add(d, serde_json::json!({"splatCore": true}))),
            ),
            (
                "an empty base mesh",
                glb(
                    |_| {},
                    |d| add(d, serde_json::json!({"splatBaseMesh": true})),
                ),
            ),
            (
                "a sparse stream that replaces none",
                glb(
                    |_| {},
                    |d| {
                        sparse(d, 0);
                    },
                ),
            ),
            (
                "a short stride",
                glb(
                    |_| {},
                    |d| {
                        let (_, view) = normals(d);
                        d["bufferViews"][view]["byteStride"] = serde_json::json!(4);
                    },
                ),
            ),
            (
                "a short stride in a sparse stream",
                glb(
                    |_| {},
                    |d| {
                        let view = sparse(d, 1);
                        d["bufferViews"][view]["byteStride"] = serde_json::json!(4);
                    },
                ),
            ),
        ];
        for (case, bytes) in cases {
            for outcome in [import(&bytes), import_trusted(&bytes)] {
                assert!(
                    outcome.assets.is_some(),
                    "{case}: {:?}",
                    outcome.diagnostics
                );
            }
        }
    }

    /// A tool reads every float stream the renderer reads of a splat GLB,
    /// and refuses one that holds a value that is not finite, by name. A
    /// running product reads none of them.
    #[test]
    fn a_non_finite_value_in_a_float_stream_is_refused_by_a_tool() {
        // Primitive 0 is the splats; 1, beside them, a core or a base mesh.
        let base_mesh = |document: &mut serde_json::Value| {
            document["meshes"][0]["primitives"][1]["extras"] =
                serde_json::json!({"splatBaseMesh": true});
        };
        let mut wrong = Vec::new();
        for (figure, primitive, streams) in [
            (
                "splats",
                0,
                &[
                    ("POSITION", "VEC3"),
                    ("_ROTATION", "VEC4"),
                    ("_SCALE", "VEC3"),
                    ("_COLOR", "VEC4"),
                    ("_ALBEDO", "VEC4"),
                    ("_NORMAL", "VEC3"),
                    ("WEIGHTS_0", "VEC4"),
                ][..],
            ),
            (
                "cards",
                0,
                &[
                    ("POSITION", "VEC3"),
                    ("_ROTATION", "VEC4"),
                    ("_SCALE", "VEC2"),
                    ("_NORMAL", "VEC3"),
                    ("WEIGHTS_0", "VEC4"),
                    ("inverseBindMatrices", "MAT4"),
                ],
            ),
            (
                "core",
                1,
                &[
                    ("POSITION", "VEC3"),
                    ("NORMAL", "VEC3"),
                    ("COLOR_0", "VEC4"),
                    ("_ALBEDO", "VEC4"),
                    ("WEIGHTS_0", "VEC4"),
                ],
            ),
            (
                "base mesh",
                1,
                &[
                    ("POSITION", "VEC3"),
                    ("NORMAL", "VEC3"),
                    ("TANGENT", "VEC4"),
                    ("TEXCOORD_0", "VEC2"),
                    ("TEXCOORD_1", "VEC2"),
                    ("COLOR_0", "VEC4"),
                    ("WEIGHTS_0", "VEC4"),
                    ("targets", "VEC3"),
                ],
            ),
        ] {
            for (name, kind) in streams {
                let extra = |document: &mut serde_json::Value| {
                    if primitive == 1 {
                        add_core(document, 160, true, |_| {});
                    }
                    if figure == "base mesh" {
                        base_mesh(document);
                    }
                    let count = if *name == "inverseBindMatrices" {
                        1
                    } else {
                        2 + primitive
                    };
                    let stream = serde_json::json!(spare_stream(document, count, kind));
                    let drawn = &mut document["meshes"][0]["primitives"][primitive];
                    match *name {
                        "inverseBindMatrices" => document["skins"][0][*name] = stream,
                        "targets" => drawn[*name] = serde_json::json!([{"POSITION": stream}]),
                        _ => drawn["attributes"][*name] = stream,
                    }
                };
                let mut bytes = if figure == "splats" {
                    glb(|_| {}, extra)
                } else {
                    cards_glb(true, |_| {}, extra)
                };
                let case = format!("{figure} {name}");
                let finite = import(&bytes);
                assert!(finite.assets.is_some(), "{case}: {:?}", finite.diagnostics);
                let first = bytes.len() - SPARE;
                for value in [f32::NAN, f32::NEG_INFINITY] {
                    bytes[first..first + 4].copy_from_slice(&value.to_le_bytes());
                    // An infinite centre has no bounds to draw within.
                    if value.is_nan() {
                        let trusted = import_trusted(&bytes);
                        assert!(
                            trusted.assets.is_some(),
                            "{case}: {:?}",
                            trusted.diagnostics
                        );
                    }
                    let refused = import(&bytes);
                    let named = refused
                        .diagnostics
                        .iter()
                        .any(|d| d.code == ImportCode::NonFiniteValue && d.message.contains(name));
                    if refused.assets.is_some() || !named {
                        let admitted = refused.assets.is_some();
                        wrong.push(format!(
                            "{case} {value}: admitted {admitted}, {:?}",
                            refused.diagnostics
                        ));
                    }
                }
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    /// Add a core to a test GLB's mesh 0, from [`core_bytes`] at `offset`
    /// in its BIN chunk, skinned when `skinned`, its attributes edited by
    /// `edit`.
    fn add_core(
        document: &mut serde_json::Value,
        offset: usize,
        skinned: bool,
        edit: impl FnOnce(&mut serde_json::Value),
    ) {
        let views = document["bufferViews"].as_array_mut().unwrap();
        let first_view = views.len();
        for (start, length) in [(0, 36), (36, 36), (72, 48), (120, 12), (132, 12), (144, 12)] {
            views.push(serde_json::json!(
                {"buffer": 0, "byteOffset": offset + start, "byteLength": length}
            ));
        }
        let accessors = document["accessors"].as_array_mut().unwrap();
        let first = accessors.len();
        for (view, component, kind, normalized) in [
            (0, 5126, "VEC3", false),
            (1, 5126, "VEC3", false),
            (2, 5126, "VEC4", false),
            (3, 5121, "VEC4", false),
            (4, 5121, "VEC4", true),
            (5, 5125, "SCALAR", false),
        ] {
            accessors.push(
                serde_json::json!({"bufferView": first_view + view, "componentType": component,
                "count": 3, "type": kind, "normalized": normalized}),
            );
        }
        accessors[first]["min"] = serde_json::json!([0.0, 1.0, 0.0]);
        accessors[first]["max"] = serde_json::json!([0.1, 1.1, 0.0]);
        let mut attributes = serde_json::json!(
            {"POSITION": first, "NORMAL": first + 1, "COLOR_0": first + 2}
        );
        if skinned {
            attributes["JOINTS_0"] = serde_json::json!(first + 3);
            attributes["WEIGHTS_0"] = serde_json::json!(first + 4);
        }
        edit(&mut attributes);
        document["meshes"][0]["primitives"]
            .as_array_mut()
            .unwrap()
            .push(
                serde_json::json!({"mode": 4, "attributes": attributes, "indices": first + 5,
                "extras": {"splatCore": true}}),
            );
    }

    /// A core beside Gaussians, and beside skinned cards, is admitted, and
    /// does not widen the splats' bounds.
    #[test]
    fn a_core_beside_gaussians_or_cards_is_admitted_inside_their_bounds() {
        let plain = import(&glb(|_| {}, |_| {})).assets.unwrap().animated_mesh;
        let outcome = import(&glb(
            |_| {},
            |document| add_core(document, 88, false, |_| {}),
        ));
        let mesh = outcome
            .assets
            .unwrap_or_else(|| panic!("admitted: {:?}", outcome.diagnostics))
            .animated_mesh;
        assert_eq!(mesh.bounds.min, plain.bounds.min);
        assert_eq!(mesh.bounds.max, plain.bounds.max);
        let outcome = import(&cards_glb(
            true,
            |_| {},
            |document| add_core(document, 160, true, |_| {}),
        ));
        assert!(outcome.assets.is_some(), "{:?}", outcome.diagnostics);
    }

    fn import_trusted(bytes: &[u8]) -> crate::AnimatedGlbImportOutcome {
        let parsed = crate::ParsedGlb::decode(bytes).expect("a GLB");
        crate::import_trusted_animated_glb(
            &SourceUri::RelativePath("splats.glb".to_owned()),
            &parsed,
            &"ab".repeat(32),
        )
    }

    /// A trusted splat GLB is read by vertex for every triangle primitive the
    /// renderer keeps, not only its core: a triangle primitive beside the
    /// splats only warns, but its attribute counts are refused on every path.
    /// A trusted core without NORMAL is admitted with a warning and draws
    /// with the renderer's default normal.
    #[test]
    fn a_trusted_splat_glb_refuses_what_its_triangles_would_read_past() {
        let cards = |edit: fn(&mut serde_json::Value), extra: fn(&mut serde_json::Value)| {
            cards_glb(
                true,
                |_| {},
                move |document| {
                    add_core(document, 160, true, edit);
                    extra(document);
                },
            )
        };
        // The core made an ordinary triangle primitive beside the cards.
        let ordinary = |document: &mut serde_json::Value| {
            document["meshes"][0]["primitives"][1]
                .as_object_mut()
                .unwrap()
                .remove("extras");
        };
        let beside = import_trusted(&cards(|_| {}, ordinary));
        assert!(beside.assets.is_some(), "{:?}", beside.diagnostics);
        assert!(beside
            .diagnostics
            .iter()
            .any(|d| !d.is_error() && d.code == ImportCode::UnsupportedFeature));
        let short = import_trusted(&cards(
            |_| {},
            |document| {
                document["meshes"][0]["primitives"][1]
                    .as_object_mut()
                    .unwrap()
                    .remove("extras");
                document["accessors"][9]["count"] = serde_json::json!(2);
            },
        ));
        assert!(short.assets.is_none());
        assert!(short
            .diagnostics
            .iter()
            .any(|d| d.code == ImportCode::AttributeLengthMismatch));

        let without_normals = import_trusted(&cards(
            |attributes| {
                attributes.as_object_mut().unwrap().remove("NORMAL");
            },
            |_| {},
        ));
        assert!(
            without_normals.assets.is_some(),
            "{:?}",
            without_normals.diagnostics
        );
        assert!(without_normals
            .diagnostics
            .iter()
            .any(|d| !d.is_error() && d.message.contains("NORMAL")));
    }

    /// A core without its normals or colours, with attributes of another
    /// length, a joint outside its skin or an index past its vertices, a
    /// second core, or a core in a mesh without splats is refused.
    #[test]
    fn malformed_cores_are_refused() {
        let refused = |bytes: Vec<u8>, code: ImportCode, word: &str| {
            let outcome = import(&bytes);
            assert!(outcome.assets.is_none(), "{word}");
            assert!(
                outcome
                    .diagnostics
                    .iter()
                    .any(|d| d.code == code && d.message.contains(word)),
                "{word}: {:?}",
                outcome.diagnostics
            );
        };
        let cards = |edit: fn(&mut serde_json::Value), extra: fn(&mut serde_json::Value)| {
            cards_glb(
                true,
                |_| {},
                move |document| {
                    add_core(document, 160, true, edit);
                    extra(document);
                },
            )
        };
        refused(
            cards(
                |attributes| {
                    attributes.as_object_mut().unwrap().remove("NORMAL");
                },
                |_| {},
            ),
            ImportCode::MalformedSource,
            "NORMAL",
        );
        refused(
            cards(
                |attributes| {
                    attributes.as_object_mut().unwrap().remove("COLOR_0");
                },
                |_| {},
            ),
            ImportCode::MalformedSource,
            "COLOR_0",
        );
        // The core's colours read as two values.
        refused(
            cards(
                |_| {},
                |document| document["accessors"][9]["count"] = serde_json::json!(2),
            ),
            ImportCode::AttributeLengthMismatch,
            "COLOR_0",
        );
        // Joint 255 of a skin of one: the joints read the weights' bytes.
        refused(
            cards(
                |_| {},
                |document| {
                    document["accessors"][10]["componentType"] = serde_json::json!(5121);
                    document["accessors"][10]["bufferView"] = serde_json::json!(12);
                },
            ),
            ImportCode::MalformedSource,
            "joint 255",
        );
        // Index 3 of three vertices: the indices read the colours' bytes.
        refused(
            cards(
                |_| {},
                |document| document["accessors"][12]["bufferView"] = serde_json::json!(10),
            ),
            ImportCode::MalformedSource,
            "indices",
        );
        refused(
            cards(
                |_| {},
                |document| {
                    let core = document["meshes"][0]["primitives"][1].clone();
                    document["meshes"][0]["primitives"]
                        .as_array_mut()
                        .unwrap()
                        .push(core);
                },
            ),
            ImportCode::UnsupportedFeature,
            "at most one core",
        );
        refused(
            cards(
                |_| {},
                |document| {
                    // The core in a mesh of its own.
                    let core = document["meshes"][0]["primitives"]
                        .as_array_mut()
                        .unwrap()
                        .remove(1);
                    document["meshes"]
                        .as_array_mut()
                        .unwrap()
                        .push(serde_json::json!({"primitives": [core]}));
                },
            ),
            ImportCode::UnsupportedFeature,
            "beside its splats",
        );
    }

    /// A GLB of two cards on one node, skinned to one joint when `skinned`,
    /// its primitive's attributes edited by `edit` and the document by
    /// `extra`. Its atlas's bytes are not an image: admission does not
    /// decode it.
    fn cards_glb(
        skinned: bool,
        edit: impl FnOnce(&mut serde_json::Value),
        extra: impl FnOnce(&mut serde_json::Value),
    ) -> Vec<u8> {
        let floats = |values: &[f32]| {
            values
                .iter()
                .flat_map(|v| v.to_le_bytes())
                .collect::<Vec<u8>>()
        };
        let mut bin = floats(&[0.0, 1.0, 0.0, 0.2, 1.1, 0.0]);
        bin.extend(floats(&[0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0]));
        bin.extend(floats(&[0.03, 0.04, 0.03, 0.04]));
        bin.extend([0u16, 0, 1, 0].iter().flat_map(|v| v.to_le_bytes()));
        bin.extend([0u8; 8]);
        bin.extend([255u8, 0, 0, 0, 255, 0, 0, 0]);
        bin.extend(floats(&[
            1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
        ]));
        bin.extend(core_bytes());
        let view = |offset: usize, length: usize| serde_json::json!({"buffer": 0, "byteOffset": offset, "byteLength": length});
        let mut attributes = serde_json::json!(
            {"POSITION": 0, "_ROTATION": 1, "_SCALE": 2, "_TILE_ORIGIN": 3}
        );
        if skinned {
            attributes["JOINTS_0"] = serde_json::json!(4);
            attributes["WEIGHTS_0"] = serde_json::json!(5);
        }
        edit(&mut attributes);
        let mut document = serde_json::json!({
            "asset": {"version": "2.0"},
            "scene": 0,
            "scenes": [{"nodes": [0, 1]}],
            "nodes": [
                {"name": "body", "mesh": 0, "translation": [0.0, 0.0, 2.0]},
                {"name": "hips"},
            ],
            "meshes": [{"primitives": [{
                "mode": 0,
                "attributes": attributes,
                "extras": {"splatKind": "billboard", "bbsplat": {"tilePx": 16, "atlasW": 32, "atlasH": 16, "atlasTexture": 0}},
            }]}],
            "accessors": [
                {"bufferView": 0, "componentType": 5126, "count": 2, "type": "VEC3",
                 "min": [0.0, 1.0, 0.0], "max": [0.2, 1.1, 0.0]},
                {"bufferView": 1, "componentType": 5126, "count": 2, "type": "VEC4"},
                {"bufferView": 2, "componentType": 5126, "count": 2, "type": "VEC2"},
                {"bufferView": 3, "componentType": 5123, "count": 2, "type": "VEC2"},
                {"bufferView": 4, "componentType": 5121, "count": 2, "type": "VEC4"},
                {"bufferView": 5, "componentType": 5121, "normalized": true, "count": 2, "type": "VEC4"},
                {"bufferView": 6, "componentType": 5126, "count": 1, "type": "MAT4"},
            ],
            "bufferViews": [view(0, 24), view(24, 32), view(56, 16), view(72, 8), view(80, 8),
                            view(88, 8), view(96, 64), view(0, 8)],
            "buffers": [{"byteLength": bin.len()}],
            "images": [{"bufferView": 7, "mimeType": "image/png"}],
            "textures": [{"source": 0}],
        });
        if skinned {
            document["nodes"][0]["skin"] = serde_json::json!(0);
            document["skins"] = serde_json::json!([{"joints": [1], "inverseBindMatrices": 6}]);
        }
        extra(&mut document);
        let mut json = serde_json::to_vec(&document).unwrap();
        json.resize(json.len().div_ceil(4) * 4, b' ');
        let mut out = Vec::new();
        out.extend_from_slice(b"glTF");
        out.extend_from_slice(&2u32.to_le_bytes());
        out.extend_from_slice(&((28 + json.len() + bin.len()) as u32).to_le_bytes());
        out.extend_from_slice(&(json.len() as u32).to_le_bytes());
        out.extend_from_slice(b"JSON");
        out.extend_from_slice(&json);
        out.extend_from_slice(&(bin.len() as u32).to_le_bytes());
        out.extend_from_slice(b"BIN\0");
        out.extend_from_slice(&bin);
        out
    }

    /// A card GLB is admitted with its cards' half-diagonals as their
    /// reach, unskinned in model space and skinned in bind space with its
    /// rig named.
    #[test]
    fn a_card_glb_is_admitted_with_its_cards_bounds() {
        let outcome = import(&cards_glb(false, |_| {}, |_| {}));
        let mesh = outcome
            .assets
            .unwrap_or_else(|| panic!("admitted: {:?}", outcome.diagnostics))
            .animated_mesh;
        // Centres reaching hypot(0.03, 0.04) = 0.05, moved by the node.
        assert_eq!(
            mesh.bounds.min.map(|v| (v * 1000.0).round()),
            [-50.0, 950.0, 1950.0]
        );
        assert_eq!(
            mesh.bounds.max.map(|v| (v * 1000.0).round()),
            [250.0, 1150.0, 2050.0]
        );
        let skinned = import(&cards_glb(true, |_| {}, |_| {}));
        let mesh = skinned
            .assets
            .unwrap_or_else(|| panic!("admitted: {:?}", skinned.diagnostics))
            .animated_mesh;
        assert_eq!(
            mesh.bounds.min.map(|v| (v * 1000.0).round()),
            [-50.0, 950.0, -50.0]
        );
        let rig = mesh.rig.expect("a skinned card GLB names its rig");
        assert_eq!(rig.joints[0].id, "hips");
    }

    /// A lit card GLB, its normals (`_NORMAL`) and albedo atlas
    /// (`extras.bbsplat.albedoTexture`) beside its colour atlas, is
    /// admitted; normals of another length, or an albedo atlas that names no
    /// texture, are refused.
    #[test]
    fn lit_card_glbs_are_admitted_and_malformed_ones_refused() {
        let lit = |normals: usize, albedo: u64| {
            import(&cards_glb(
                false,
                |attributes| attributes["_NORMAL"] = serde_json::json!(normals),
                move |document| {
                    document["meshes"][0]["primitives"][0]["extras"]["bbsplat"]["albedoTexture"] =
                        serde_json::json!(albedo);
                    document["accessors"]
                        .as_array_mut()
                        .unwrap()
                        .push(serde_json::json!(
                            {"bufferView": 0, "componentType": 5126, "count": 1, "type": "VEC3"}
                        ));
                },
            ))
        };
        // The normals read the centres' floats; the albedo is the atlas.
        let admitted = lit(0, 0);
        assert!(admitted.assets.is_some(), "{:?}", admitted.diagnostics);
        let short = lit(7, 0);
        assert!(short.diagnostics.iter().any(|d| {
            d.code == ImportCode::AttributeLengthMismatch && d.message.contains("_NORMAL")
        }));
        let nameless = lit(0, 4);
        assert!(nameless
            .diagnostics
            .iter()
            .any(|d| d.code == ImportCode::MalformedSource && d.message.contains("albedo")));
    }

    /// A GLB's card primitives share one atlas pair: a second primitive on
    /// the same atlas with another albedo atlas, or with one where the
    /// first has none, is refused; the same pair is admitted.
    #[test]
    fn card_primitives_share_one_atlas_and_one_albedo_atlas() {
        let pair = |first: Option<u64>, second: Option<u64>| {
            import(&cards_glb(
                false,
                |_| {},
                move |document| {
                    let mut other = document["meshes"][0]["primitives"][0].clone();
                    if let Some(albedo) = second {
                        other["extras"]["bbsplat"]["albedoTexture"] = serde_json::json!(albedo);
                    }
                    if let Some(albedo) = first {
                        document["meshes"][0]["primitives"][0]["extras"]["bbsplat"]
                            ["albedoTexture"] = serde_json::json!(albedo);
                    }
                    document["meshes"][0]["primitives"]
                        .as_array_mut()
                        .unwrap()
                        .push(other);
                    // A second texture, on the same image, as an albedo.
                    document["textures"]
                        .as_array_mut()
                        .unwrap()
                        .push(serde_json::json!({"source": 0}));
                },
            ))
        };
        for (first, second) in [(None, Some(1)), (Some(1), None), (Some(0), Some(1))] {
            let refused = pair(first, second);
            assert!(refused.assets.is_none(), "{first:?}, {second:?}");
            assert!(
                refused.diagnostics.iter().any(|d| {
                    d.code == ImportCode::UnsupportedFeature && d.message.contains("albedo atlas")
                }),
                "{first:?}, {second:?}: {:?}",
                refused.diagnostics
            );
        }
        for (first, second) in [(None, None), (Some(1), Some(1))] {
            let admitted = pair(first, second);
            assert!(
                admitted.assets.is_some(),
                "{first:?}, {second:?}: {:?}",
                admitted.diagnostics
            );
        }
    }

    /// A card primitive without its tiles, with tiles of the wrong type or
    /// count, without a tile size or naming no atlas texture is refused,
    /// and so are cards beside Gaussians.
    #[test]
    fn malformed_card_glbs_are_refused() {
        let refused = |bytes: Vec<u8>, code: ImportCode, word: &str| {
            let outcome = import(&bytes);
            assert!(outcome.assets.is_none(), "{word}");
            assert!(
                outcome
                    .diagnostics
                    .iter()
                    .any(|d| d.code == code && d.message.contains(word)),
                "{word}: {:?}",
                outcome.diagnostics
            );
        };
        refused(
            cards_glb(
                false,
                |attributes| {
                    attributes.as_object_mut().unwrap().remove("_TILE_ORIGIN");
                },
                |_| {},
            ),
            ImportCode::MalformedSource,
            "_TILE_ORIGIN",
        );
        refused(
            cards_glb(
                false,
                |_| {},
                |document| {
                    document["accessors"][3]["componentType"] = serde_json::json!(5126);
                },
            ),
            ImportCode::MalformedSource,
            "_TILE_ORIGIN",
        );
        refused(
            cards_glb(
                false,
                |_| {},
                |document| document["accessors"][3]["count"] = serde_json::json!(1),
            ),
            ImportCode::AttributeLengthMismatch,
            "_TILE_ORIGIN",
        );
        refused(
            cards_glb(
                false,
                |_| {},
                |document| {
                    document["meshes"][0]["primitives"][0]["extras"]["bbsplat"]
                        .as_object_mut()
                        .unwrap()
                        .remove("tilePx");
                },
            ),
            ImportCode::MalformedSource,
            "tiles' side",
        );
        refused(
            cards_glb(
                false,
                |_| {},
                |document| {
                    document["meshes"][0]["primitives"][0]["extras"]["bbsplat"]["atlasTexture"] =
                        serde_json::json!(3);
                },
            ),
            ImportCode::MalformedSource,
            "atlas",
        );
        refused(
            cards_glb(
                false,
                |_| {},
                |document| {
                    // A Gaussian primitive beside the cards, reading the
                    // cards' streams.
                    document["accessors"]
                        .as_array_mut()
                        .unwrap()
                        .push(serde_json::json!(
                            {"bufferView": 1, "componentType": 5126, "count": 2, "type": "VEC3"}
                        ));
                    document["meshes"][0]["primitives"]
                        .as_array_mut()
                        .unwrap()
                        .push(serde_json::json!({"mode": 0, "attributes":
                            {"POSITION": 0, "_ROTATION": 1, "_SCALE": 7, "_COLOR": 5}}));
                },
            ),
            ImportCode::UnsupportedFeature,
            "not both",
        );
    }

    /// A skinned splat GLB without clips names its rig, held in place, so
    /// clip packs can bind to it and its joints can be read.
    #[test]
    fn a_skinned_splat_glb_names_its_rig() {
        let bytes = include_bytes!("../../../../fixtures/render/assets/splats/skinned-arm.glb");
        let outcome = import(bytes);
        let mesh = outcome
            .assets
            .unwrap_or_else(|| panic!("admitted: {:?}", outcome.diagnostics))
            .animated_mesh;
        let rig = mesh.rig.expect("a skinned splat GLB names its rig");
        let ids: Vec<&str> = rig.joints.iter().map(|joint| joint.id.as_str()).collect();
        assert_eq!(ids, ["arm", "root"]);
        assert_eq!(rig.structural_root_ids, ["root"]);
        assert_eq!(
            rig.root_convention,
            render_model::AnimationRootConvention::InPlace
        );
        assert!(mesh.clips.is_empty());
    }

    /// Whether a tool refuses `bytes` with an error that names `locus`.
    fn refused_at(bytes: &[u8], locus: &str) -> Result<(), String> {
        let outcome = import(bytes);
        if outcome.assets.is_none()
            && outcome
                .diagnostics
                .iter()
                .any(|d| d.is_error() && d.locus.contains(locus))
        {
            Ok(())
        } else {
            Err(format!("{:?}", outcome.diagnostics))
        }
    }

    /// Edit a core added to a test GLB: `views` and `accessors` are its
    /// first buffer view and accessor.
    fn with_core(
        document: &mut serde_json::Value,
        offset: usize,
        skinned: bool,
        edit: impl FnOnce(&mut serde_json::Value, usize, usize),
    ) {
        let views = document["bufferViews"].as_array().unwrap().len();
        let accessors = document["accessors"].as_array().unwrap().len();
        add_core(document, offset, skinned, |_| {});
        edit(document, views, accessors);
    }

    /// A tool reports a stream whose stride is shorter than its element,
    /// which the gltf crate would panic on, by its accessor.
    #[test]
    fn a_stream_with_a_short_stride_is_reported_by_a_tool() {
        let stride = |view: usize| {
            move |d: &mut serde_json::Value| d["bufferViews"][view]["byteStride"] = 4.into()
        };
        let cases = [
            ("splat POSITION", glb(|_| {}, stride(0)), "accessors[0]"),
            ("splat _SCALE", glb(|_| {}, stride(2)), "accessors[2]"),
            (
                "card POSITION",
                cards_glb(false, |_| {}, stride(0)),
                "accessors[0]",
            ),
            (
                "card _SCALE",
                cards_glb(false, |_| {}, stride(2)),
                "accessors[2]",
            ),
            (
                "base mesh POSITION",
                glb(
                    |_| {},
                    |d| {
                        with_core(d, 88, false, |d, views, _| {
                            d["meshes"][0]["primitives"][1]["extras"] =
                                serde_json::json!({"splatBaseMesh": true});
                            d["bufferViews"][views]["byteStride"] = 4.into();
                        })
                    },
                ),
                "accessors[4]",
            ),
            (
                "inverseBindMatrices",
                cards_glb(true, |_| {}, stride(6)),
                "source.skins",
            ),
        ];
        for (case, bytes, locus) in cases {
            refused_at(&bytes, locus).unwrap_or_else(|d| panic!("{case}: {d}"));
        }
    }

    /// A tool reports triangle indices and joints of a component type
    /// their stream may not have, which the gltf crate would panic on.
    #[test]
    fn indices_or_joints_of_a_type_they_may_not_have_are_reported_by_a_tool() {
        for component in [5120, 5122, 5126] {
            let bytes = glb(
                |_| {},
                |d| {
                    with_core(d, 88, false, |d, _, first| {
                        d["accessors"][first + 5]["componentType"] = component.into();
                    })
                },
            );
            refused_at(&bytes, "primitives[1].indices")
                .unwrap_or_else(|d| panic!("indices {component}: {d}"));
        }
        for component in [5120, 5122, 5125, 5126] {
            let bytes = cards_glb(
                true,
                |_| {},
                |d| {
                    with_core(d, 160, true, |d, _, first| {
                        d["accessors"][first + 3]["componentType"] = component.into();
                    })
                },
            );
            refused_at(&bytes, "primitives[1].attributes.JOINTS_0")
                .unwrap_or_else(|d| panic!("JOINTS_0 {component}: {d}"));
        }
    }

    /// A tool reports a stream without values or a sparse one that replaces
    /// none, and one of the wrong shape, which a debug build of the gltf
    /// crate would panic on.
    #[test]
    fn an_empty_or_misshapen_stream_is_reported_by_a_tool() {
        let cases = [
            (
                "sparse POSITION that replaces none",
                glb(
                    |_| {},
                    |d| {
                        d["accessors"][0]["sparse"] = serde_json::json!({
                            "count": 0,
                            "indices": {"bufferView": 0, "componentType": 5121},
                            "values": {"bufferView": 0},
                        })
                    },
                ),
                "accessors[0]",
            ),
            (
                "no indices",
                glb(
                    |_| {},
                    |d| {
                        with_core(d, 88, false, |d, _, first| {
                            d["accessors"][first + 5]["count"] = 0.into();
                        })
                    },
                ),
                "primitives[1].indices",
            ),
            (
                "indices of two components",
                glb(
                    |_| {},
                    |d| {
                        with_core(d, 88, false, |d, _, first| {
                            d["accessors"][first + 5]["type"] = "VEC2".into();
                            d["accessors"][first + 5]["count"] = 1.into();
                        })
                    },
                ),
                "primitives[1].indices",
            ),
            (
                "joints of three components",
                cards_glb(
                    true,
                    |_| {},
                    |d| {
                        with_core(d, 160, true, |d, _, first| {
                            d["accessors"][first + 3]["type"] = "VEC3".into();
                        })
                    },
                ),
                "primitives[1].attributes.JOINTS_0",
            ),
            (
                "no inverse bind matrices",
                cards_glb(true, |_| {}, |d| d["accessors"][6]["count"] = 0.into()),
                "source.skins",
            ),
            (
                "inverse bind matrices of four components",
                cards_glb(true, |_| {}, |d| d["accessors"][6]["type"] = "VEC4".into()),
                "source.skins",
            ),
        ];
        for (case, bytes, locus) in cases {
            refused_at(&bytes, locus).unwrap_or_else(|d| panic!("{case}: {d}"));
        }
    }
}
