//! `rusty asset lighten`: a tree's lighter mesh as a file, made before a
//! product ships it, so that no game spends its time on it. It makes what
//! `Graphics.CreateFoliageMesh` does.

use std::fs;

use render_model::{
    lighter_foliage, read_inline_static_mesh, write_static_mesh, LighterFoliage, StaticMeshAsset,
    STATIC_MESH_EXTENSION,
};
use serde_json::{json, Value};

use crate::arguments::LightenOptions;

pub(crate) fn lighten(options: &LightenOptions) -> Result<Value, String> {
    let LightenOptions { mesh, output, .. } = options;
    let failed = |error: String| format!("RUSTY_ASSET_LIGHTEN: `{}`: {error}", mesh.display());
    let bytes = fs::read(mesh).map_err(|error| failed(error.to_string()))?;
    let plant = match mesh.to_string_lossy().ends_with(STATIC_MESH_EXTENSION) {
        true => read_inline_static_mesh(&bytes),
        false => serde_json::from_slice(&bytes).map_err(|error| error.to_string()),
    }
    .map_err(failed)?;
    let lighter = lighter(&plant, options).map_err(failed)?;
    write_static_mesh(&lighter)
        .and_then(|file| fs::write(output, file).map_err(|error| error.to_string()))
        .map_err(|error| format!("RUSTY_ASSET_LIGHTEN: `{}`: {error}", output.display()))?;
    let triangles = |mesh: &StaticMeshAsset| mesh.payload.layout.index_count / 3;
    Ok(json!({
        "path": output.display().to_string(),
        "triangles": triangles(&lighter),
        "of": triangles(&plant),
    }))
}

/// `plant`'s lighter mesh, with the material slots it still draws.
fn lighter(plant: &StaticMeshAsset, options: &LightenOptions) -> Result<StaticMeshAsset, String> {
    let share = LighterFoliage {
        leaves: options.leaves,
        branches: options.branches,
        cover: options.cover,
    };
    let payload = lighter_foliage(&plant.payload, &options.leaf_slots, share)?;
    let drawn = |slot| (payload.groups.iter()).any(|group| group.material_slot == slot);
    let mut material_slots = plant.material_slots.clone();
    material_slots.retain(|bound| drawn(bound.slot));
    Ok(StaticMeshAsset {
        payload,
        material_slots,
        ..plant.clone()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const TREE: &str = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../fixtures/csharp-static-mesh/triangle"
    );

    #[test]
    fn a_mesh_is_read_in_either_form_and_written_as_a_file_that_reads_back() {
        let folder = tempfile::tempdir().expect("a folder");
        let made = |form: &str, name: &str| {
            let output = folder.path().join(name);
            let options = LightenOptions {
                mesh: format!("{TREE}{form}").into(),
                output: output.clone(),
                leaf_slots: vec![0],
                leaves: 1.0,
                branches: 0.2,
                cover: 0.25,
            };
            let said = lighten(&options).expect("a lighter mesh");
            assert_eq!((&said["triangles"], &said["of"]), (&json!(1), &json!(1)));
            fs::read(output).expect("its file")
        };
        let file = made(STATIC_MESH_EXTENSION, "binary.rstatmsh");
        assert_eq!(file, made(".static-mesh.json", "json.rstatmsh"));
        let whole = read_inline_static_mesh(&fs::read(format!("{TREE}.rstatmsh")).unwrap());
        let (whole, lighter) = (whole.unwrap(), read_inline_static_mesh(&file).unwrap());
        assert_eq!(lighter.material_slots, whole.material_slots);
        lighter.validate().expect("a mesh as any other");
        let width =
            |mesh: &StaticMeshAsset| mesh.payload.bounds.max[0] - mesh.payload.bounds.min[0];
        assert!(
            (width(&lighter) / width(&whole) - 0.5).abs() < 1e-3,
            "its card shrank"
        );
    }
}
