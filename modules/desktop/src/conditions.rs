//! Conditions a part must meet, set in the app (ADR-153). They are the
//! assertions of the document; this module adds words, units and the form.

use crate::edge_creation::{commit, positive_length, signed_length};
use crate::editor::{feature_tree, EditorEvidence, FeatureEditResult, Rebuilt};
use opencad_ai::{evaluate_assertion, AssertionContext, DesignPatch, PatchOperation};
use opencad_core::{Assertion, AssertionKind, AssertionSeverity, OpenCadError, Result};
use opencad_file::{
    apply_patch_to_document, document_design_state, read_ocad, write_ocad, DocumentHistory,
    OcadDocument,
};
use opencad_geometry::GeometryKernel;
use serde::{Deserialize, Serialize};

/// One condition of a document and whether the part meets it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConditionRow {
    pub id: String,
    pub name: String,
    pub severity: AssertionSeverity,
    pub passed: bool,
    /// The rule in words, with units.
    pub rule: String,
    /// The value it was compared with. Absent when it cannot be measured.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub measured: Option<String>,
}

/// A rule the form can create. Limits carry units and are fixed values.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum ConditionRule {
    /// Mass at the default density, such as `0.5 kg` or `500 g`.
    MassAtMost { max: String },
    /// Outer size of the part along each axis.
    SizeWithin { x: String, y: String, z: String },
    /// Value of a length parameter, both limits included.
    LengthRange {
        parameter: String,
        min: String,
        max: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum ConditionEdit {
    Add {
        name: String,
        severity: AssertionSeverity,
        rule: ConditionRule,
    },
    Remove {
        id: String,
    },
}

/// A requested change, tied to the document that was reviewed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConditionRequest {
    pub document_id: String,
    pub revision: String,
    pub edit: ConditionEdit,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ConditionPlan {
    pub request: ConditionRequest,
    /// The added condition, or the removed one, with the part as it is now.
    pub condition: ConditionRow,
    pub patch: DesignPatch,
    /// The part as it is; a condition does not change it.
    pub evidence: EditorEvidence,
}

fn invalid(message: &str) -> OpenCadError {
    OpenCadError::validation(format!("condition: {message}"))
}

/// At most six decimals, without trailing zeros.
fn number(value: f64) -> String {
    let text = format!("{value:.6}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    if text == "-0" { "0" } else { text }.into()
}

fn millimetres(values: &[f64]) -> String {
    let values: Vec<_> = values.iter().map(|v| number(v * 1000.)).collect();
    format!("{} mm", values.join(" × "))
}

/// Rule and measured value of an assertion, in words.
fn words(kind: &AssertionKind, context: &AssertionContext) -> (String, Option<String>) {
    match kind {
        AssertionKind::ParameterRange {
            parameter_name,
            min_m,
            max_m,
        } => {
            let value = context.parameter_values.get(parameter_name);
            (
                format!(
                    "{parameter_name} from {} to {}",
                    millimetres(&[*min_m]),
                    millimetres(&[*max_m])
                ),
                value.map(|v| millimetres(&[*v])),
            )
        }
        AssertionKind::MassRange { min_kg, max_kg } => (
            if *min_kg <= 0. {
                format!("mass at most {} kg", number(*max_kg))
            } else {
                format!("mass from {} to {} kg", number(*min_kg), number(*max_kg))
            },
            context.mass_kg.map(|m| format!("{} kg", number(m))),
        ),
        AssertionKind::BoundingBoxWithin { max_m } => (
            format!("size within {}", millimetres(max_m)),
            // To the micrometre: finer digits are the margin of the kernel.
            context
                .bounding_box_size_m
                .map(|size| millimetres(&size.map(|v| (v * 1e6).round() / 1e6))),
        ),
        AssertionKind::BodyCount { expected } => (
            format!("exactly {expected} solid bodies"),
            context.body_count.map(|count| count.to_string()),
        ),
        AssertionKind::RequiredReference { ref_id } => (
            format!("reference {ref_id} resolves"),
            context
                .reference_provenance
                .iter()
                .find(|provenance| provenance.ref_id == *ref_id)
                .map(|provenance| format!("{:?}", provenance.status).to_lowercase()),
        ),
        AssertionKind::AssemblyDofAtMost { max_dof } => {
            (format!("at most {max_dof} degrees of freedom"), None)
        }
        AssertionKind::InterferenceAtMost { max_count } => {
            (format!("at most {max_count} interferences"), None)
        }
        AssertionKind::MotionInterferenceAtMost { max_count, .. } => {
            (format!("at most {max_count} interferences in motion"), None)
        }
    }
}

pub(crate) fn row(assertion: &Assertion, context: &AssertionContext) -> ConditionRow {
    let (rule, measured) = words(&assertion.kind, context);
    ConditionRow {
        id: assertion.id.clone(),
        name: assertion.name.clone(),
        severity: assertion.severity,
        passed: evaluate_assertion(assertion, context).passed,
        rule,
        measured,
    }
}

/// Every condition of `doc`, in the order of the document.
pub(crate) fn condition_rows(doc: &OcadDocument, context: &AssertionContext) -> Vec<ConditionRow> {
    doc.assertions.iter().map(|a| row(a, context)).collect()
}

/// `Light: mass at most 0.5 kg, but it is 0.609233 kg` for each required
/// condition that is not met.
pub(crate) fn unmet(rows: &[ConditionRow]) -> Option<String> {
    let words: Vec<_> = rows
        .iter()
        .filter(|row| !row.passed && row.severity == AssertionSeverity::Required)
        .map(|row| match &row.measured {
            Some(measured) => format!("{}: {}, but it is {measured}", row.name, row.rule),
            None => format!("{}: {}, which could not be measured", row.name, row.rule),
        })
        .collect();
    (!words.is_empty()).then(|| words.join("; "))
}

fn kilograms(text: &str) -> Result<f64> {
    let text = text.trim();
    let (value, scale) = if let Some(value) = text.strip_suffix("kg") {
        (value, 1.)
    } else if let Some(value) = text.strip_suffix('g') {
        (value, 1e-3)
    } else {
        return Err(invalid("the mass needs a unit, kg or g"));
    };
    value
        .trim()
        .parse::<f64>()
        .ok()
        .map(|value| value * scale)
        .filter(|value| value.is_finite() && *value > 0.)
        .ok_or_else(|| invalid("the mass must be a positive number with kg or g"))
}

fn assertion_kind(doc: &OcadDocument, rule: &ConditionRule) -> Result<AssertionKind> {
    // The document stores numbers, so a parameter in a limit would not stay live.
    let fixed = |text: &str| {
        if opencad_graph::parameter_names_in_expr(text).is_empty() {
            Ok(())
        } else {
            Err(invalid("a limit must be a fixed length, not a parameter"))
        }
    };
    match rule {
        ConditionRule::MassAtMost { max } => Ok(AssertionKind::MassRange {
            min_kg: 0.,
            max_kg: kilograms(max)?,
        }),
        ConditionRule::SizeWithin { x, y, z } => {
            let limit = |text: &String| {
                fixed(text)?;
                positive_length(doc, text, |m| invalid(&format!("a size limit {m}")))
            };
            Ok(AssertionKind::BoundingBoxWithin {
                max_m: [limit(x)?, limit(y)?, limit(z)?],
            })
        }
        ConditionRule::LengthRange {
            parameter,
            min,
            max,
        } => {
            if opencad_graph::param_eval::is_angle_parameter(parameter) {
                return Err(invalid("only length parameters can have a range"));
            }
            let limit = |text: &String| {
                fixed(text)?;
                signed_length(doc, text, |m| invalid(&format!("a limit {m}")))
            };
            Ok(AssertionKind::ParameterRange {
                parameter_name: parameter.clone(),
                min_m: limit(min)?,
                max_m: limit(max)?,
            })
        }
    }
}

pub fn plan_condition_edit_with_kernel<K: GeometryKernel>(
    doc: &OcadDocument,
    request: &ConditionRequest,
    kernel: &K,
) -> Result<ConditionPlan> {
    if request.document_id != doc.metadata.id.as_str()
        || request.revision != feature_tree(doc)?.revision
    {
        return Err(invalid("stale or foreign document"));
    }
    let measured = || Rebuilt::new(doc, kernel)?.evidence_and_context(doc, kernel);
    let (operation, condition, evidence) = match &request.edit {
        ConditionEdit::Add {
            name,
            severity,
            rule,
        } => {
            if name.trim().is_empty() {
                return Err(invalid("name is required"));
            }
            let id = (1..=doc.assertions.len() + 1)
                .map(|n| format!("assertion:condition_{n}"))
                .find(|id| !doc.assertions.iter().any(|a| &a.id == id))
                .ok_or_else(|| invalid("no free condition identity"))?;
            let assertion = Assertion::new(id, name.trim(), *severity, assertion_kind(doc, rule)?);
            assertion.validate()?;
            let (evidence, context) = measured()?;
            let row = row(&assertion, &context);
            if let Some(problem) = unmet(std::slice::from_ref(&row)) {
                return Err(invalid(&format!(
                    "the part does not meet it yet. {problem}. Change the part first, or add it as a condition that only reports"
                )));
            }
            (PatchOperation::AddAssertion { assertion }, row, evidence)
        }
        ConditionEdit::Remove { id } => {
            let assertion = doc
                .assertions
                .iter()
                .find(|a| &a.id == id)
                .ok_or_else(|| OpenCadError::not_found(format!("condition '{id}'")))?;
            // A part that cannot be built must not keep its conditions locked.
            let (evidence, context) = measured().unwrap_or_default();
            let row = row(assertion, &context);
            (
                PatchOperation::RemoveAssertion { id: id.clone() },
                row,
                evidence,
            )
        }
    };
    let patch = DesignPatch::new(vec![operation])
        .with_revision_precondition(&document_design_state(doc))?;
    opencad_ai::ensure_patch_valid(&opencad_file::dry_run_patch_document(doc, &patch))?;
    apply_patch_to_document(&mut doc.clone(), &patch)?;
    Ok(ConditionPlan {
        request: request.clone(),
        condition,
        patch,
        evidence,
    })
}

pub fn plan_document_condition_edit(
    path: &str,
    request: &ConditionRequest,
) -> Result<ConditionPlan> {
    plan_condition_edit_with_kernel(
        &read_ocad(path)?,
        request,
        &opencad_kernel_occt::OcctGeometryKernel::new(),
    )
}

/// Write the reviewed change. It does not alter the shape, so other conditions
/// that already fail do not stop it.
pub fn apply_document_condition_edit(
    path: &str,
    request: &ConditionRequest,
    history: Option<DocumentHistory>,
) -> Result<FeatureEditResult> {
    let mut doc = read_ocad(path)?;
    let kernel = opencad_kernel_occt::OcctGeometryKernel::new();
    let plan = plan_condition_edit_with_kernel(&doc, request, &kernel)?;
    let label = match request.edit {
        ConditionEdit::Add { .. } => "Add condition",
        ConditionEdit::Remove { .. } => "Remove condition",
    };
    let mut history = history.unwrap_or_default();
    let result = commit(&mut doc, &plan.patch, plan.evidence, &mut history, label)?;
    if feature_tree(&read_ocad(path)?)?.revision != request.revision {
        return Err(invalid("document changed during verification"));
    }
    write_ocad(path, &doc)?;
    Ok(result)
}
