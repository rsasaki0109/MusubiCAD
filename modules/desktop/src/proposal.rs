//! Review of a proposed DesignPatch, such as one written by an AI agent, before
//! it is applied to the open part (ADR-154).

use crate::conditions::{condition_rows, row, unmet, ConditionRow};
use crate::edge_creation::{commit, publish};
use crate::editor::{feature_tree, source_checks, EditorEvidence, FeatureEditResult, Rebuilt};
use crate::effect_checks::{check_expected_effects, expected_effect_label};
use crate::material_diff::compare_bodies;
use crate::version_compare::{comparison_views, described_changes, ComparisonView};
use opencad_ai::DesignPatch;
use opencad_core::{DocumentKind, OpenCadError, Result, ValidationLevel};
use opencad_file::{
    apply_patch_to_document, dry_run_patch_document, read_ocad, DocumentHistory, OcadDocument,
};
use opencad_kernel_occt::OcctGeometryKernel;
use serde::{Deserialize, Serialize};

/// Where a proposal comes from.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum ProposalSource {
    /// A DesignPatch JSON file.
    File { path: String },
    /// The DesignPatch JSON itself, as text.
    Text { text: String },
}

/// A proposal to review, tied to the document it is reviewed against.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProposalRequest {
    pub document_id: String,
    pub revision: String,
    pub source: ProposalSource,
}

/// The reviewed patch, sent back to be applied.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProposalApply {
    pub document_id: String,
    pub revision: String,
    pub patch: DesignPatch,
}

/// Material that the proposal adds and removes.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ProposalShape {
    pub unchanged_mm3: f64,
    pub added_mm3: f64,
    pub removed_mm3: f64,
    pub views: Vec<ComparisonView>,
}

/// An effect the proposal promises and whether it happens.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PromisedEffect {
    pub effect: String,
    pub passed: bool,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ProposalReview {
    pub document_id: String,
    pub revision: String,
    /// Exactly what is applied if the proposal is accepted.
    pub patch: DesignPatch,
    /// Why the proposal cannot be applied. Empty when it can.
    pub problems: Vec<String>,
    /// Changed parameters and features, in words.
    pub changes: Vec<String>,
    /// Further differences in the design that `changes` does not describe.
    pub other_changes: usize,
    /// Absent when there is nothing to compare; `shape_unavailable` says why.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shape: Option<ProposalShape>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shape_unavailable: Option<String>,
    /// Conditions of the changed part.
    pub conditions: Vec<ConditionRow>,
    /// Conditions the proposal drops or replaces, judged on the changed part.
    pub removed_conditions: Vec<ConditionRow>,
    pub effects: Vec<PromisedEffect>,
    /// Findings that the proposal brings and that do not stop it.
    pub warnings: Vec<String>,
}

fn invalid(message: &str) -> OpenCadError {
    OpenCadError::validation(format!("proposal: {message}"))
}

fn read_patch(source: &ProposalSource) -> Result<DesignPatch> {
    let text = match source {
        ProposalSource::File { path } => &std::fs::read_to_string(path)
            .map_err(|error| invalid(&format!("the file cannot be read: {error}")))?,
        ProposalSource::Text { text } => text,
    };
    serde_json::from_str(text)
        .map_err(|error| invalid(&format!("this is not a DesignPatch: {error}")))
}

/// A proposal carried out in memory, with everything needed to judge it.
struct Candidate {
    before: OcadDocument,
    after: OcadDocument,
    kernel: OcctGeometryKernel,
    built: Rebuilt,
    evidence: EditorEvidence,
    conditions: Vec<ConditionRow>,
    removed_conditions: Vec<ConditionRow>,
    /// The part as it is now, or why it cannot be built. A proposal may be the repair.
    current: Result<Rebuilt>,
    effects: Vec<PromisedEffect>,
    problems: Vec<String>,
}

impl Candidate {
    fn new(path: &str, document_id: &str, revision: &str, patch: &DesignPatch) -> Result<Self> {
        let before = read_ocad(path)?;
        if before.metadata.kind != DocumentKind::Part {
            return Err(invalid("only proposals for parts can be reviewed"));
        }
        if document_id != before.metadata.id.as_str() || revision != feature_tree(&before)?.revision
        {
            return Err(invalid("stale or foreign document"));
        }
        opencad_ai::ensure_patch_valid(&dry_run_patch_document(&before, patch))?;
        let mut after = before.clone();
        apply_patch_to_document(&mut after, patch)?;
        source_checks(&after)?;

        let kernel = OcctGeometryKernel::new();
        let built = Rebuilt::new(&after, &kernel)
            .map_err(|error| error.with_context("the changed part cannot be built"))?;
        built.has_display_mesh(&kernel)?;
        let (evidence, context) = built.evidence_and_context(&after, &kernel)?;
        let current = Rebuilt::new(&before, &kernel);

        let conditions = condition_rows(&after, &context);
        let removed_conditions = before
            .assertions
            .iter()
            .filter(|old| !after.assertions.contains(old))
            .map(|old| row(old, &context))
            .collect();
        let mass_before = current
            .as_ref()
            .ok()
            .and_then(|built| built.evidence_and_context(&before, &kernel).ok())
            .and_then(|(_, context)| context.mass_kg);
        let mass_delta_kg = context.mass_kg.zip(mass_before).map(|(new, old)| new - old);
        let effects: Vec<_> = check_expected_effects(
            &patch.expected_effects,
            &before,
            &after,
            mass_delta_kg,
            None,
        )
        .into_iter()
        .map(|check| PromisedEffect {
            effect: expected_effect_label(&check.effect),
            passed: check.passed,
            message: check.message,
        })
        .collect();

        let mut problems: Vec<_> = unmet(&conditions).into_iter().collect();
        problems.extend(
            effects
                .iter()
                .filter(|effect| !effect.passed)
                .map(|e| format!("Promised but not so: {}; {}", e.effect, e.message)),
        );
        Ok(Self {
            before,
            after,
            kernel,
            built,
            evidence,
            conditions,
            removed_conditions,
            current,
            effects,
            problems,
        })
    }

    fn shape(&self) -> Result<ProposalShape> {
        let current = self
            .current
            .as_ref()
            .map_err(|error| invalid(&format!("the part as it is cannot be built: {error}")))?;
        let body = |built: &'_ Rebuilt, which: &str| {
            let body = built.model.active_body().cloned();
            body.ok_or_else(|| invalid(&format!("the {which} part has no solid body")))
        };
        let before = body(current, "current")?;
        let after = body(&self.built, "changed")?;
        let diff = compare_bodies(&self.kernel, &before, &after)?;
        Ok(ProposalShape {
            unchanged_mm3: diff.unchanged_mm3,
            added_mm3: diff.added_mm3,
            removed_mm3: diff.removed_mm3,
            views: comparison_views(&diff)?,
        })
    }

    /// Warnings of the changed part that the current one does not have.
    fn warnings(&self) -> Result<Vec<String>> {
        let found = |doc: &OcadDocument, built: Option<&Rebuilt>| -> Result<Vec<String>> {
            let mut messages = opencad_file::document_warnings(doc);
            if let Some(built) = built {
                let refs = &doc.semantic_refs;
                messages.extend(built.model.idle_cut_warnings(&self.kernel, refs)?);
            }
            messages.retain(|message| message.level == ValidationLevel::Warning);
            Ok(messages.into_iter().map(|m| m.message).collect())
        };
        let known = found(&self.before, self.current.as_ref().ok())?;
        let mut warnings = found(&self.after, Some(&self.built))?;
        warnings.retain(|warning| !known.contains(warning));
        Ok(warnings)
    }
}

/// Carry out a proposal in memory and report what it does. Nothing is written.
///
/// A proposal that breaks a required condition or a promise is reported with its
/// problems, so it can be seen. One that is malformed, does not fit this document
/// or does not build is an error.
pub fn review_document_proposal(path: &str, request: &ProposalRequest) -> Result<ProposalReview> {
    let patch = read_patch(&request.source)?;
    let candidate = Candidate::new(path, &request.document_id, &request.revision, &patch)?;
    let (shape, shape_unavailable) = match candidate.shape() {
        Ok(shape) => (Some(shape), None),
        Err(error) => (None, Some(error.to_string())),
    };
    let (changes, other_changes) = described_changes(&candidate.before, &candidate.after);
    let warnings = candidate.warnings()?;
    Ok(ProposalReview {
        document_id: request.document_id.clone(),
        revision: request.revision.clone(),
        patch,
        problems: candidate.problems,
        changes,
        other_changes,
        shape,
        shape_unavailable,
        conditions: candidate.conditions,
        removed_conditions: candidate.removed_conditions,
        effects: candidate.effects,
        warnings,
    })
}

/// Judge the reviewed patch again and write it, unless it has a problem or the
/// document changed.
pub fn apply_document_proposal(
    path: &str,
    request: &ProposalApply,
    history: Option<DocumentHistory>,
) -> Result<FeatureEditResult> {
    let candidate = Candidate::new(
        path,
        &request.document_id,
        &request.revision,
        &request.patch,
    )?;
    if !candidate.problems.is_empty() {
        return Err(invalid(&candidate.problems.join("; ")));
    }
    let mut doc = candidate.before;
    let result = commit(
        &mut doc,
        &request.patch,
        candidate.evidence,
        &mut history.unwrap_or_default(),
        "Apply proposal",
    )?;
    publish(path, &doc, &request.document_id, &request.revision)?;
    Ok(result)
}
