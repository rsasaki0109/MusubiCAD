//! Verified edits of a library instance's parameter overrides (ADR-114 §4,
//! MCAD-P19-004). A literal value sets or replaces one override; `null`
//! removes it so the instance uses the library default. The plan regenerates
//! the assembly before and after and reports the instance's volume, bounds
//! and BOM line on both sides. Apply re-plans and commits through DesignPatch
//! history. An edit that changes nothing is a no-op: an empty patch, and no
//! write or history entry.

use std::collections::BTreeMap;
use std::path::Path;

use opencad_ai::{DesignPatch, PatchOperation};
use opencad_assembly::{AssemblyRegenReport, ComponentSourceKind, LibraryResolver};
use opencad_core::{DocumentKind, Result, ValidationMessage};
use opencad_file::{
    apply_patch_to_document, apply_patch_with_history, read_ocad, write_ocad, DocumentHistory,
    DocumentHistoryState, OcadDocument,
};
use opencad_geometry::GeometryKernel;
use serde::{Deserialize, Serialize};

use crate::libraries::assembly_project_root;
use crate::library_insert::{
    assembly_part_warnings, document_revision, failed_instances, invalid, line_quantity,
    regenerate, LibraryBomLine, MIN_INSTANCE_VOLUME_M3,
};

/// The transport intent of one override edit.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LibraryOverride {
    /// Design-state revision from `inspect_libraries`.
    pub revision: String,
    /// The library instance to edit.
    pub instance: String,
    /// The exposed parameter.
    pub name: String,
    /// An explicit unit-bearing literal such as `"12 mm"`; `null` (or
    /// absent) removes the override.
    #[serde(default)]
    pub value: Option<String>,
}

/// One side of an override edit: the instance's overrides and, when it
/// regenerated, its volume and world bounds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LibraryInstanceState {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub parameter_overrides: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub volume_m3: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bounds_min_m: Option<[f64; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bounds_max_m: Option<[f64; 3]>,
    /// Why the instance did not regenerate (before the edit only; an edit
    /// that leaves it failing is refused).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// A reviewed override edit. Nothing is written.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LibraryOverridePlan {
    pub edit: LibraryOverride,
    pub component_id: String,
    pub reference: String,
    /// `true` when the edit changes nothing; `patch` is then empty.
    pub no_op: bool,
    pub before: LibraryInstanceState,
    pub after: LibraryInstanceState,
    /// The BOM line the instance leaves, with its quantity before and after.
    pub bom_line_before: LibraryBomLine,
    /// The BOM line the instance joins, with its quantity before and after.
    pub bom_line_after: LibraryBomLine,
    /// Findings the edit brings, such as a cut that misses its body.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<ValidationMessage>,
    pub patch: DesignPatch,
}

/// A committed override edit.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LibraryOverrideResult {
    pub plan: LibraryOverridePlan,
    /// Design-state revision of the assembly after the edit.
    pub revision: String,
    pub history: DocumentHistoryState,
}

fn instance_state<K: GeometryKernel>(
    report: &AssemblyRegenReport,
    instance: &str,
    overrides: &BTreeMap<String, String>,
    kernel: &K,
) -> Result<LibraryInstanceState> {
    let mut state = LibraryInstanceState {
        parameter_overrides: overrides.clone(),
        volume_m3: None,
        bounds_min_m: None,
        bounds_max_m: None,
        error: None,
    };
    let result = report
        .instances
        .iter()
        .find(|i| i.instance_id.as_str() == instance);
    match result {
        Some(result) => match (&result.status, &result.body) {
            (opencad_assembly::InstanceRegenStatus::Ok, Some(body)) => {
                let volume = kernel
                    .mass_properties(body, crate::DEFAULT_DENSITY_KG_PER_M3)?
                    .volume_m3;
                let bounds = kernel.bounding_box(body)?;
                state.volume_m3 = Some(volume);
                state.bounds_min_m = Some(bounds.min);
                state.bounds_max_m = Some(bounds.max);
            }
            (opencad_assembly::InstanceRegenStatus::Failed(message), _) => {
                state.error = Some(message.clone());
            }
            (opencad_assembly::InstanceRegenStatus::Ok, None) => {
                state.error = Some("the instance produced no body".into());
            }
        },
        None => state.error = Some("the instance was not regenerated".into()),
    }
    Ok(state)
}

/// Plan an override edit on the assembly `doc` read from `path`,
/// regenerating with `kernel`. Writes nothing.
pub fn plan_library_override_with_kernel<K: GeometryKernel>(
    path: &Path,
    doc: &OcadDocument,
    edit: &LibraryOverride,
    kernel: &K,
) -> Result<LibraryOverridePlan> {
    if doc.metadata.kind != DocumentKind::Assembly {
        return Err(invalid(
            "library overrides are edited in assembly documents only",
        ));
    }
    let model = doc
        .assembly
        .as_ref()
        .ok_or_else(|| invalid("assembly document is missing its assembly model"))?;
    if document_revision(doc)? != edit.revision {
        return Err(invalid(
            "the assembly changed since it was inspected; inspect it again",
        ));
    }
    let instance = model
        .instances
        .iter()
        .find(|i| i.id.as_str() == edit.instance)
        .ok_or_else(|| invalid(format!("the assembly has no instance '{}'", edit.instance)))?;
    let component = model
        .component(&instance.component)
        .ok_or_else(|| invalid(format!("instance '{}' has no component", edit.instance)))?;
    let reference = match (&component.source_kind, &component.library) {
        (ComponentSourceKind::LibraryPart, Some(reference)) => reference.clone(),
        _ => {
            return Err(invalid(format!(
                "instance '{}' is not a library part; only library parts have overrides",
                edit.instance
            )))
        }
    };

    let project_root = assembly_project_root(path);
    let libraries = LibraryResolver::load(&project_root)?;
    let resolved = libraries.resolve(component)?;
    let exposed = resolved
        .exposed_parameters
        .iter()
        .find(|p| p.name == edit.name)
        .ok_or_else(|| {
            invalid(format!(
                "library entry '{reference}' does not expose parameter '{}'",
                edit.name
            ))
        })?;

    let current = instance.parameter_overrides.get(&edit.name);
    let mut overrides_after = instance.parameter_overrides.clone();
    let operation = match &edit.value {
        Some(value) => {
            let value = value.trim();
            opencad_assembly::library::validate_parameter_overrides(&BTreeMap::from([(
                edit.name.clone(),
                value.to_string(),
            )]))?;
            exposed.admits(value)?;
            if current.map(String::as_str) == Some(value) {
                None
            } else {
                overrides_after.insert(edit.name.clone(), value.to_string());
                Some(PatchOperation::SetInstanceParameterOverride {
                    instance_id: edit.instance.clone(),
                    name: edit.name.clone(),
                    value: value.to_string(),
                })
            }
        }
        None => match current {
            None => None,
            Some(_) => {
                overrides_after.remove(&edit.name);
                Some(PatchOperation::RemoveInstanceParameterOverride {
                    instance_id: edit.instance.clone(),
                    name: edit.name.clone(),
                })
            }
        },
    };
    let no_op = operation.is_none();
    let mut patch = DesignPatch::new(operation.into_iter().collect());
    if !no_op {
        patch.intent = Some(match &edit.value {
            Some(value) => format!("Set {} = {} on {}", edit.name, value.trim(), edit.instance),
            None => format!(
                "Reset {} on {} to the library default",
                edit.name, edit.instance
            ),
        });
    }

    let mut candidate = doc.clone();
    if !no_op {
        apply_patch_to_document(&mut candidate, &patch)?;
    }
    let candidate_model = candidate
        .assembly
        .as_ref()
        .ok_or_else(|| invalid("patched document lost its assembly model"))?;

    let before_report = regenerate(&project_root, doc, model, &libraries, kernel)?;
    let before = instance_state(
        &before_report,
        &edit.instance,
        &instance.parameter_overrides,
        kernel,
    )?;
    let mut warnings = Vec::new();
    let after = if no_op {
        before.clone()
    } else {
        let after_report = regenerate(
            &project_root,
            &candidate,
            candidate_model,
            &libraries,
            kernel,
        )?;
        let before_failed = failed_instances(&before_report);
        if let Some((id, message)) = failed_instances(&after_report)
            .into_iter()
            .find(|(id, _)| !before_failed.contains_key(id) || id == &edit.instance)
        {
            return Err(invalid(format!(
                "the edited assembly does not regenerate: instance '{id}' failed: {message}"
            )));
        }
        warnings = assembly_part_warnings(&after_report)
            .since(&assembly_part_warnings(&before_report))
            .messages();
        instance_state(&after_report, &edit.instance, &overrides_after, kernel)?
    };
    match after.volume_m3 {
        Some(volume) if volume.is_finite() && volume >= MIN_INSTANCE_VOLUME_M3 => {}
        Some(volume) => {
            return Err(invalid(format!(
                "the edited instance regenerates to {volume:e} m^3, below 1 mm^3"
            )))
        }
        None if no_op => {}
        None => return Err(invalid("the edited instance produced no body")),
    }

    let line = |overrides: &BTreeMap<String, String>| -> Result<LibraryBomLine> {
        Ok(LibraryBomLine {
            reference: reference.to_string(),
            revision: resolved.revision.as_str().to_string(),
            parameter_overrides: overrides.clone(),
            quantity_before: line_quantity(doc, model, component.id.as_str(), overrides)?,
            quantity_after: line_quantity(
                &candidate,
                candidate_model,
                component.id.as_str(),
                overrides,
            )?,
        })
    };
    Ok(LibraryOverridePlan {
        edit: edit.clone(),
        component_id: component.id.to_string(),
        reference: reference.to_string(),
        no_op,
        bom_line_before: line(&instance.parameter_overrides)?,
        bom_line_after: line(&overrides_after)?,
        before,
        after,
        warnings,
        patch,
    })
}

/// Apply a re-planned override edit to `doc` through DesignPatch history. A
/// no-op changes neither `doc` nor `history`; on error neither changes.
pub fn apply_library_override_with_kernel<K: GeometryKernel>(
    path: &Path,
    doc: &mut OcadDocument,
    edit: &LibraryOverride,
    history: &mut DocumentHistory,
    kernel: &K,
) -> Result<LibraryOverrideResult> {
    let plan = plan_library_override_with_kernel(path, doc, edit, kernel)?;
    if plan.no_op {
        return Ok(LibraryOverrideResult {
            revision: edit.revision.clone(),
            history: DocumentHistoryState::new(history.clone()),
            plan,
        });
    }
    let mut candidate = doc.clone();
    let mut next = history.clone();
    let description = plan
        .patch
        .intent
        .clone()
        .unwrap_or_else(|| "Edit library override".to_string());
    apply_patch_with_history(&mut candidate, &plan.patch, &mut next, description)?;
    let result = LibraryOverrideResult {
        revision: document_revision(&candidate)?,
        history: DocumentHistoryState::new(next.clone()),
        plan,
    };
    *doc = candidate;
    *history = next;
    Ok(result)
}

/// Plan an override edit on the assembly at `path` with the OCCT kernel.
pub fn plan_document_library_override(
    path: &Path,
    edit: &LibraryOverride,
) -> Result<LibraryOverridePlan> {
    let doc = read_ocad(path)?;
    plan_library_override_with_kernel(
        path,
        &doc,
        edit,
        &opencad_kernel_occt::OcctGeometryKernel::new(),
    )
}

/// Re-plan and apply an override edit to the assembly at `path`, then write
/// it. A no-op writes nothing; otherwise the file is written only if it did
/// not change during verification.
pub fn apply_document_library_override(
    path: &Path,
    edit: &LibraryOverride,
    history: Option<DocumentHistory>,
) -> Result<LibraryOverrideResult> {
    let mut doc = read_ocad(path)?;
    let result = apply_library_override_with_kernel(
        path,
        &mut doc,
        edit,
        &mut history.unwrap_or_default(),
        &opencad_kernel_occt::OcctGeometryKernel::new(),
    )?;
    if result.plan.no_op {
        return Ok(result);
    }
    if document_revision(&read_ocad(path)?)? != edit.revision {
        return Err(invalid("the assembly changed during verification"));
    }
    write_ocad(path, &doc)?;
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn null_and_absent_values_both_remove() {
        for value in [
            serde_json::json!({"revision": "r", "instance": "instance:a", "name": "length", "value": null}),
            serde_json::json!({"revision": "r", "instance": "instance:a", "name": "length"}),
        ] {
            let edit: LibraryOverride = serde_json::from_value(value).unwrap();
            assert!(edit.value.is_none());
        }
        let err = serde_json::from_value::<LibraryOverride>(serde_json::json!({
            "revision": "r", "instance": "instance:a", "name": "length", "unit": "mm"
        }))
        .unwrap_err();
        assert!(err.to_string().contains("unit"), "{err}");
    }
}
