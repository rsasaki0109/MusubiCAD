//! Verified insertion of library parts into an assembly (ADR-114 §3,
//! MCAD-P19-003). The frontend sends an intent with explicit-unit
//! translation and rotation literals; the backend resolves the pinned entry,
//! admits the overrides, builds one DesignPatch, regenerates the candidate
//! assembly and reports the new instance's volume, bounds and BOM line. Apply
//! re-plans from the current source and commits through DesignPatch history.

use std::collections::BTreeMap;
use std::path::Path;

use opencad_ai::{DesignPatch, PatchOperation};
use opencad_assembly::library::{parse_unit_literal, ExposedUnitKind};
use opencad_assembly::warnings::InstanceWarnings;
use opencad_assembly::{
    bom_expanded_model, AssemblyModel, AssemblyRegenReport, Component, Instance,
    InstanceRegenStatus, LibraryRef, LibraryResolver, Placement,
};
use opencad_core::{
    ComponentId, DocumentKind, InstanceId, OpenCadError, Result, ValidationMessage,
};
use opencad_feature::FeatureRegistry;
use opencad_file::{
    apply_patch_to_document, apply_patch_with_history, read_ocad, write_ocad, DocumentHistory,
    DocumentHistoryState, OcadDocument,
};
use opencad_geometry::{GeometryKernel, RigidTransform};
use serde::{Deserialize, Serialize};

use crate::libraries::assembly_project_root;

/// Smallest solid an inserted instance may regenerate to: 1 mm³, the same
/// floor as `lib verify`.
pub(crate) const MIN_INSTANCE_VOLUME_M3: f64 = 1e-9;

/// Rotation entries within this of 0 or ±1 are stored exactly, so a quarter
/// or half turn keeps a canonical matrix (`cos 180°` is not exactly -1).
const ROTATION_SNAP: f64 = 1e-12;

/// The transport intent of one library insert. Lengths and angles are
/// explicit unit-bearing literals such as `"25 mm"` and `"180 deg"`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LibraryInsert {
    /// Design-state revision from `inspect_libraries`.
    pub revision: String,
    /// Library entry as `nickname:entry`.
    pub reference: String,
    /// Display name of the new instance.
    pub name: String,
    /// Position along global X, Y and Z.
    pub translation: [String; 3],
    /// Rotation about global X, Y and Z, applied in that order (extrinsic);
    /// absent means `0 deg` about every axis.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rotation: Option<[String; 3]>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub parameter_overrides: BTreeMap<String, String>,
}

/// The BOM line an inserted instance joins: the same library entry,
/// revision and overrides (ADR-113 §6). Counted over the assembly's own
/// instances and patterns.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LibraryBomLine {
    pub reference: String,
    pub revision: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub parameter_overrides: BTreeMap<String, String>,
    /// Occurrences on this line before the edit; 0 means a new line.
    pub quantity_before: usize,
    pub quantity_after: usize,
}

/// A reviewed insert. Nothing is written.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LibraryInsertPlan {
    pub insert: LibraryInsert,
    pub component_id: String,
    /// `true` when the assembly already had a component for the reference.
    pub reuses_component: bool,
    pub instance_id: String,
    /// The pinned library revision the entry resolved at.
    pub library_revision: String,
    /// The stored placement: translation in metres and the rotation matrix
    /// `Rz · Ry · Rx`.
    pub placement: RigidTransform,
    /// Regenerated volume of the new instance.
    pub volume_m3: f64,
    /// Regenerated world bounds of the new instance.
    pub bounds_min_m: [f64; 3],
    pub bounds_max_m: [f64; 3],
    pub bom_line: LibraryBomLine,
    /// Findings the insert brings, such as a cut that misses its body.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<ValidationMessage>,
    pub patch: DesignPatch,
}

/// A committed insert.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LibraryInsertResult {
    pub plan: LibraryInsertPlan,
    /// Design-state revision of the written assembly.
    pub revision: String,
    pub history: DocumentHistoryState,
}

pub(crate) fn invalid(message: impl Into<String>) -> OpenCadError {
    OpenCadError::validation(message.into())
}

pub(crate) fn document_revision(doc: &OcadDocument) -> Result<String> {
    opencad_ai::design_state_revision(&opencad_file::document_design_state(doc))
}

/// The rotation matrix of extrinsic X, then Y, then Z rotations, in radians:
/// `Rz(z) · Ry(y) · Rx(x)`.
pub fn rotation_matrix_xyz(x: f64, y: f64, z: f64) -> [[f64; 3]; 3] {
    let (sx, cx) = x.sin_cos();
    let (sy, cy) = y.sin_cos();
    let (sz, cz) = z.sin_cos();
    let matrix = [
        [cz * cy, cz * sy * sx - sz * cx, cz * sy * cx + sz * sx],
        [sz * cy, sz * sy * sx + cz * cx, sz * sy * cx - cz * sx],
        [-sy, cy * sx, cy * cx],
    ];
    matrix.map(|row| {
        row.map(|v| {
            if v.abs() <= ROTATION_SNAP {
                0.0
            } else if (v.abs() - 1.0).abs() <= ROTATION_SNAP {
                v.signum()
            } else {
                v
            }
        })
    })
}

/// Parse the intent's explicit-unit translation and rotation into the stored
/// placement form.
pub fn insert_placement(insert: &LibraryInsert) -> Result<RigidTransform> {
    let mut translation_m = [0.0; 3];
    for (axis, (value, text)) in ["X", "Y", "Z"]
        .iter()
        .zip(translation_m.iter_mut().zip(&insert.translation))
    {
        *value = parse_unit_literal(text, ExposedUnitKind::Length)
            .map_err(|e| invalid(format!("translation {axis}: {e}")))?;
    }
    let mut angles = [0.0; 3];
    if let Some(rotation) = &insert.rotation {
        for (axis, (value, text)) in ["X", "Y", "Z"].iter().zip(angles.iter_mut().zip(rotation)) {
            *value = parse_unit_literal(text, ExposedUnitKind::Angle)
                .map_err(|e| invalid(format!("rotation about {axis}: {e}")))?;
        }
    }
    Ok(RigidTransform {
        translation_m,
        rotation: rotation_matrix_xyz(angles[0], angles[1], angles[2]),
    })
}

/// The first `prefix_stem` or `prefix_stem_N` (N ≥ 2) that appears nowhere
/// in the assembly model, so the new ID is free among every kind of ID.
fn free_id(model_json: &str, prefix: &str, stem: &str) -> String {
    let taken = |id: &str| model_json.contains(&format!("\"{id}\""));
    let first = format!("{prefix}:{stem}");
    if !taken(&first) {
        return first;
    }
    (2usize..)
        .map(|n| format!("{prefix}:{stem}_{n}"))
        .find(|id| !taken(id))
        .unwrap_or(first)
}

/// Findings of the parts in a regenerated assembly. The mock kernel does not
/// compute what a cut removes, so builds without OCCT have none.
pub fn assembly_part_warnings(report: &AssemblyRegenReport) -> InstanceWarnings {
    if cfg!(feature = "occt") {
        report.part_warnings()
    } else {
        InstanceWarnings::default()
    }
}

pub(crate) fn failed_instances(report: &AssemblyRegenReport) -> BTreeMap<String, String> {
    report
        .instances
        .iter()
        .filter_map(|instance| match &instance.status {
            InstanceRegenStatus::Failed(message) => {
                Some((instance.instance_id.as_str().to_string(), message.clone()))
            }
            InstanceRegenStatus::Ok => None,
        })
        .collect()
}

pub(crate) fn regenerate<K: GeometryKernel>(
    project_root: &Path,
    doc: &OcadDocument,
    model: &AssemblyModel,
    libraries: &LibraryResolver,
    kernel: &K,
) -> Result<AssemblyRegenReport> {
    opencad_assembly::regenerate_assembly_with_libraries(
        model,
        &doc.metadata.id,
        project_root,
        kernel,
        &FeatureRegistry::with_defaults(),
        &mut crate::preview::load_child_document,
        Some(libraries),
    )
}

/// Regenerate the assembly `doc` stored at `path`. Libraries are loaded when
/// the project has a table.
pub(crate) fn regenerate_file_assembly<K: GeometryKernel>(
    path: &Path,
    doc: &OcadDocument,
    kernel: &K,
) -> Result<AssemblyRegenReport> {
    let project_root = assembly_project_root(path);
    let libraries = LibraryResolver::load_if_present(&project_root)?;
    let model = doc
        .assembly
        .as_ref()
        .ok_or_else(|| invalid("assembly document is missing its assembly model"))?;
    opencad_assembly::regenerate_assembly_with_libraries(
        model,
        &doc.metadata.id,
        &project_root,
        kernel,
        &FeatureRegistry::with_defaults(),
        &mut crate::preview::load_child_document,
        libraries.as_ref(),
    )
}

/// Regenerate an assembly before and after a history step and refuse the step
/// if any instance newly fails. Libraries are loaded when the project has a
/// table.
pub(crate) fn verify_assembly_step<K: GeometryKernel>(
    path: &Path,
    before: &OcadDocument,
    after: &OcadDocument,
    kernel: &K,
) -> Result<()> {
    let before_failed = regenerate_file_assembly(path, before, kernel)
        .map(|r| failed_instances(&r))
        .unwrap_or_default();
    if let Some((id, message)) = failed_instances(&regenerate_file_assembly(path, after, kernel)?)
        .into_iter()
        .find(|(id, _)| !before_failed.contains_key(id))
    {
        return Err(invalid(format!(
            "the assembly would not regenerate: instance '{id}' failed: {message}"
        )));
    }
    Ok(())
}

/// Occurrences of `component` with exactly `overrides` in the assembly,
/// patterns expanded.
pub(crate) fn line_quantity(
    doc: &OcadDocument,
    model: &AssemblyModel,
    component: &str,
    overrides: &BTreeMap<String, String>,
) -> Result<usize> {
    let expanded = bom_expanded_model(model, &doc.metadata.id)?;
    Ok(expanded
        .instances
        .iter()
        .filter(|i| i.component.as_str() == component && &i.parameter_overrides == overrides)
        .count())
}

/// Plan an insert into the assembly `doc` read from `path`, regenerating
/// with `kernel`. Writes nothing.
pub fn plan_library_insert_with_kernel<K: GeometryKernel>(
    path: &Path,
    doc: &OcadDocument,
    insert: &LibraryInsert,
    kernel: &K,
) -> Result<LibraryInsertPlan> {
    if doc.metadata.kind != DocumentKind::Assembly {
        return Err(invalid(
            "library parts are inserted into assembly documents only",
        ));
    }
    let model = doc
        .assembly
        .as_ref()
        .ok_or_else(|| invalid("assembly document is missing its assembly model"))?;
    if document_revision(doc)? != insert.revision {
        return Err(invalid(
            "the assembly changed since it was inspected; inspect it again",
        ));
    }
    let name = insert.name.trim();
    if name.is_empty() {
        return Err(invalid("the instance name must not be empty"));
    }
    let placement = insert_placement(insert)?;

    // Resolve through the pinned table: pin, entry files and document
    // identity, as regeneration does.
    let project_root = assembly_project_root(path);
    let libraries = LibraryResolver::load(&project_root)?;
    let reference = LibraryRef::parse(&insert.reference)?;
    let resolved = libraries.resolve_reference(&reference)?;
    opencad_assembly::library::validate_parameter_overrides(&insert.parameter_overrides)?;
    for (parameter, value) in &insert.parameter_overrides {
        let exposed = resolved
            .exposed_parameters
            .iter()
            .find(|p| p.name == *parameter)
            .ok_or_else(|| {
                invalid(format!(
                    "library entry '{reference}' does not expose parameter '{parameter}'"
                ))
            })?;
        exposed.admits(value)?;
    }

    let model_json = serde_json::to_string(model)?;
    let existing = model
        .components
        .iter()
        .find(|c| c.library.as_ref() == Some(&reference));
    let mut operations = Vec::new();
    let component_id = match existing {
        Some(component) => component.id.clone(),
        None => {
            let id = ComponentId::new(free_id(&model_json, "component", &reference.entry))?;
            operations.push(PatchOperation::AddComponent {
                component: Component::library_part(
                    id.clone(),
                    reference.clone(),
                    resolved.document.clone(),
                ),
            });
            id
        }
    };
    let instance_id = InstanceId::new(free_id(&model_json, "instance", &reference.entry))?;
    let mut instance = Instance::new(
        instance_id.clone(),
        component_id.clone(),
        Placement::new(placement),
        name,
    );
    instance.parameter_overrides = insert.parameter_overrides.clone();
    operations.push(PatchOperation::AddInstance { instance });
    let mut patch = DesignPatch::new(operations);
    patch.intent = Some(format!("Insert library part {reference} as '{name}'"));

    let mut candidate = doc.clone();
    apply_patch_to_document(&mut candidate, &patch)?;
    let candidate_model = candidate
        .assembly
        .as_ref()
        .ok_or_else(|| invalid("patched document lost its assembly model"))?;

    // Refuse an insert that newly breaks any instance, including itself.
    let before_report = regenerate(&project_root, doc, model, &libraries, kernel)?;
    let before = failed_instances(&before_report);
    let after = regenerate(
        &project_root,
        &candidate,
        candidate_model,
        &libraries,
        kernel,
    )?;
    if let Some((id, message)) = failed_instances(&after)
        .into_iter()
        .find(|(id, _)| !before.contains_key(id))
    {
        return Err(invalid(format!(
            "the inserted assembly does not regenerate: instance '{id}' failed: {message}"
        )));
    }
    let body = after
        .instances
        .iter()
        .find(|i| i.instance_id == instance_id)
        .and_then(|i| i.body.as_ref())
        .ok_or_else(|| invalid("the inserted instance produced no body"))?;
    let volume_m3 = kernel
        .mass_properties(body, crate::DEFAULT_DENSITY_KG_PER_M3)?
        .volume_m3;
    if !volume_m3.is_finite() || volume_m3 < MIN_INSTANCE_VOLUME_M3 {
        return Err(invalid(format!(
            "the inserted instance regenerates to {volume_m3:e} m^3, below 1 mm^3"
        )));
    }
    let bounds = kernel.bounding_box(body)?;

    let overrides = &insert.parameter_overrides;
    let quantity_before = line_quantity(doc, model, component_id.as_str(), overrides)?;
    let quantity_after = line_quantity(
        &candidate,
        candidate_model,
        component_id.as_str(),
        overrides,
    )?;

    Ok(LibraryInsertPlan {
        insert: insert.clone(),
        component_id: component_id.to_string(),
        reuses_component: existing.is_some(),
        instance_id: instance_id.to_string(),
        library_revision: resolved.revision.as_str().to_string(),
        warnings: assembly_part_warnings(&after)
            .since(&assembly_part_warnings(&before_report))
            .messages(),
        placement,
        volume_m3,
        bounds_min_m: bounds.min,
        bounds_max_m: bounds.max,
        bom_line: LibraryBomLine {
            reference: reference.to_string(),
            revision: resolved.revision.as_str().to_string(),
            parameter_overrides: overrides.clone(),
            quantity_before,
            quantity_after,
        },
        patch,
    })
}

/// Apply a re-planned insert to `doc` through DesignPatch history. On error
/// neither `doc` nor `history` changes.
pub fn apply_library_insert_with_kernel<K: GeometryKernel>(
    path: &Path,
    doc: &mut OcadDocument,
    insert: &LibraryInsert,
    history: &mut DocumentHistory,
    kernel: &K,
) -> Result<LibraryInsertResult> {
    let plan = plan_library_insert_with_kernel(path, doc, insert, kernel)?;
    let mut candidate = doc.clone();
    let mut next = history.clone();
    apply_patch_with_history(
        &mut candidate,
        &plan.patch,
        &mut next,
        format!("Insert library part {}", plan.bom_line.reference),
    )?;
    let result = LibraryInsertResult {
        revision: document_revision(&candidate)?,
        history: DocumentHistoryState::new(next.clone()),
        plan,
    };
    *doc = candidate;
    *history = next;
    Ok(result)
}

/// Plan an insert into the assembly at `path` with the OCCT kernel.
pub fn plan_document_library_insert(
    path: &Path,
    insert: &LibraryInsert,
) -> Result<LibraryInsertPlan> {
    let doc = read_ocad(path)?;
    plan_library_insert_with_kernel(
        path,
        &doc,
        insert,
        &opencad_kernel_occt::OcctGeometryKernel::new(),
    )
}

/// Re-plan and apply an insert to the assembly at `path`, then write it. The
/// file is written only if it did not change during verification.
pub fn apply_document_library_insert(
    path: &Path,
    insert: &LibraryInsert,
    history: Option<DocumentHistory>,
) -> Result<LibraryInsertResult> {
    let mut doc = read_ocad(path)?;
    let result = apply_library_insert_with_kernel(
        path,
        &mut doc,
        insert,
        &mut history.unwrap_or_default(),
        &opencad_kernel_occt::OcctGeometryKernel::new(),
    )?;
    if document_revision(&read_ocad(path)?)? != insert.revision {
        return Err(invalid("the assembly changed during verification"));
    }
    write_ocad(path, &doc)?;
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn deg(v: f64) -> f64 {
        v.to_radians()
    }

    #[test]
    fn half_turn_about_x_is_stored_exactly() {
        assert_eq!(
            rotation_matrix_xyz(deg(180.0), 0.0, 0.0),
            [[1.0, 0.0, 0.0], [0.0, -1.0, 0.0], [0.0, 0.0, -1.0]]
        );
    }

    #[test]
    fn rotations_apply_x_then_y_then_z() {
        // X 90° maps +Y to +Z; Z 90° then maps +Z to +Z and +X to +Y.
        let r = rotation_matrix_xyz(deg(90.0), 0.0, deg(90.0));
        let apply = |v: [f64; 3]| -> [f64; 3] {
            [0, 1, 2].map(|i| (0..3).map(|j| r[i][j] * v[j]).sum::<f64>())
        };
        assert_eq!(apply([0.0, 1.0, 0.0]), [0.0, 0.0, 1.0]);
        assert_eq!(apply([1.0, 0.0, 0.0]), [0.0, 1.0, 0.0]);
        assert_eq!(apply([0.0, 0.0, 1.0]), [1.0, 0.0, 0.0]);
    }

    #[test]
    fn arbitrary_rotations_are_orthonormal_with_unit_determinant() {
        let r = rotation_matrix_xyz(0.3, -1.1, 2.4);
        for i in 0..3 {
            for j in 0..3 {
                let dot: f64 = (0..3).map(|k| r[i][k] * r[j][k]).sum();
                let expected = if i == j { 1.0 } else { 0.0 };
                assert!((dot - expected).abs() < 1e-12);
            }
        }
        let det = r[0][0] * (r[1][1] * r[2][2] - r[1][2] * r[2][1])
            - r[0][1] * (r[1][0] * r[2][2] - r[1][2] * r[2][0])
            + r[0][2] * (r[1][0] * r[2][1] - r[1][1] * r[2][0]);
        assert!((det - 1.0).abs() < 1e-12);
    }

    fn intent(translation: [&str; 3], rotation: Option<[&str; 3]>) -> LibraryInsert {
        LibraryInsert {
            revision: String::new(),
            reference: "fasteners:iso4762_screw".into(),
            name: "Screw".into(),
            translation: translation.map(str::to_string),
            rotation: rotation.map(|r| r.map(str::to_string)),
            parameter_overrides: BTreeMap::new(),
        }
    }

    #[test]
    fn placement_requires_explicit_units() {
        let placement = insert_placement(&intent(
            ["10 mm", "2 cm", "0 m"],
            Some(["180 deg", "0 rad", "0 deg"]),
        ))
        .unwrap();
        assert!((placement.translation_m[0] - 0.01).abs() < 1e-15);
        assert!((placement.translation_m[1] - 0.02).abs() < 1e-15);
        assert_eq!(placement.rotation[1][1], -1.0);

        for (bad, needle) in [
            (intent(["10", "0 mm", "0 mm"], None), "translation X"),
            (intent(["0 mm", "0 deg", "0 mm"], None), "translation Y"),
            (
                intent(["0 mm", "0 mm", "0 mm"], Some(["0 deg", "5 mm", "0 deg"])),
                "rotation about Y",
            ),
            (
                intent(["0 mm", "0 mm", "0 mm"], Some(["0 deg", "0 deg", "x"])),
                "rotation about Z",
            ),
        ] {
            let err = insert_placement(&bad).unwrap_err().to_string();
            assert!(err.contains(needle), "{err}");
        }
    }

    #[test]
    fn free_ids_skip_every_taken_id() {
        let json = r#"{"a":"instance:screw","b":"instance:screw_2","c":"component:screw"}"#;
        assert_eq!(free_id(json, "instance", "screw"), "instance:screw_3");
        assert_eq!(free_id(json, "component", "screw"), "component:screw_2");
        assert_eq!(free_id(json, "instance", "bracket"), "instance:bracket");
    }

    #[test]
    fn intents_refuse_unknown_fields() {
        let err = serde_json::from_value::<LibraryInsert>(serde_json::json!({
            "revision": "r", "reference": "a:b", "name": "n",
            "translation": ["0 mm", "0 mm", "0 mm"], "scale": 2
        }))
        .unwrap_err();
        assert!(err.to_string().contains("scale"), "{err}");
    }
}
