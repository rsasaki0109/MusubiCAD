//! ADR-123: verified lofts through ordered, compatible sketch sections.
use crate::edge_creation::{
    commit, corner_bounds, current_body, free_feature_id, publish, regenerated,
};
use crate::editor::{
    feature_tree, verify_editor_document, verify_editor_document_native, EditorEvidence,
    FeatureEditResult,
};
use crate::loft_shape::{predict, Frame, Outline, Section};
use crate::pattern_creation::{body, moments};
use opencad_ai::{DesignPatch, FeaturePosition, PatchOperation};
use opencad_core::{OpenCadError, Result};
use opencad_feature::{
    profile_to_solved, FeatureDefinition, FeatureNode, LoftFeature, LoftSection, PartModel,
};
use opencad_file::{
    apply_patch_to_document, document_design_state, read_ocad, DocumentHistory, OcadDocument,
};
use opencad_geometry::{BooleanOp, ExtrudeOperation, GeometryKernel, KernelBody};
use serde::{Deserialize, Serialize};

pub const MAX_LOFT_SECTIONS: usize = 5;
/// Added for the target when bodies are combined, relative to its volume.
const TARGET_TOLERANCE: f64 = 1e-9;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LoftMode {
    /// Offered while the part has no body.
    NewBody,
    Join,
    Cut,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum LoftOutline {
    Circle { radius_m: f64 },
    Polygon { corners: usize },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LoftChoice {
    pub sketch_feature: String,
    pub sketch_name: String,
    pub profile_ref: String,
    pub outline: LoftOutline,
    pub center_m: [f64; 3],
    /// Sections of one group can be lofted together.
    pub group: usize,
    /// Position along the group's common direction.
    pub height_m: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LoftCreationState {
    pub document_id: String,
    pub revision: String,
    pub suggested_feature_id: String,
    pub max_sections: usize,
    pub modes: Vec<LoftMode>,
    /// Current body for `join` and `cut`.
    pub target_feature: Option<String>,
    pub target_name: Option<String>,
    pub sections: Vec<LoftChoice>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LoftSectionInput {
    pub sketch_feature: String,
    pub profile_ref: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LoftCreate {
    pub document_id: String,
    pub revision: String,
    /// In order from one end to the other.
    pub sections: Vec<LoftSectionInput>,
    pub mode: LoftMode,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LoftCreatePlan {
    pub create: LoftCreate,
    pub feature_id: String,
    pub sections: Vec<LoftChoice>,
    /// Volume of the loft alone.
    pub loft_volume_m3: f64,
    /// Volume added to or removed from the part.
    pub changed_volume_m3: f64,
    pub volume_m3: f64,
    pub patch: DesignPatch,
    pub evidence: EditorEvidence,
}

fn invalid(message: &str) -> OpenCadError {
    OpenCadError::validation(format!("loft creation: {message}"))
}

/// Usable outlines of active sketches, grouped by compatibility.
fn choices(doc: &OcadDocument, model: &PartModel) -> Vec<(LoftChoice, Section)> {
    let mut found: Vec<(LoftChoice, Section)> = Vec::new();
    for id in doc.feature_graph.ordered_ids() {
        let Some(node) = model.nodes.get(id).filter(|node| !node.suppressed) else {
            continue;
        };
        let FeatureDefinition::Sketch(owner) = &node.definition else {
            continue;
        };
        let owners = doc
            .feature_nodes
            .iter()
            .filter(|f| matches!(&f.definition, FeatureDefinition::Sketch(s) if s.sketch_id == owner.sketch_id))
            .count();
        let Some(sketch) = model.sketches.get(&owner.sketch_id) else {
            continue;
        };
        if owners != 1 {
            continue;
        }
        for profile_ref in sketch
            .profiles
            .iter()
            .filter(|p| p.is_closed())
            .filter_map(|p| p.profile_ref.as_deref())
        {
            // The plane is resolved separately, so a datum plane is no obstacle.
            let mut flat = sketch.clone();
            flat.workplane = opencad_sketch::workplane::Workplane::xy();
            let Some(section) = profile_to_solved(&flat, profile_ref)
                .ok()
                .and_then(|profile| Section::new(model, &sketch.workplane, &profile))
            else {
                continue;
            };
            let leader = found.iter().find(|(_, other)| other.joins(&section));
            let group = leader.map_or_else(
                || found.iter().map(|(c, _)| c.group + 1).max().unwrap_or(0),
                |(c, _)| c.group,
            );
            let height_m = section.height(&Frame::new(&leader.map_or(&section, |(_, s)| s).plane));
            found.push((
                LoftChoice {
                    sketch_feature: id.clone(),
                    sketch_name: node.name.clone(),
                    profile_ref: profile_ref.into(),
                    outline: match &section.outline {
                        Outline::Circle { radius, .. } => LoftOutline::Circle { radius_m: *radius },
                        Outline::Polygon(corners) => LoftOutline::Polygon {
                            corners: corners.len(),
                        },
                    },
                    center_m: section.center(),
                    group,
                    height_m,
                },
                section,
            ));
        }
    }
    // A group on a single plane has nothing to connect.
    let usable: Vec<bool> = found
        .iter()
        .map(|(choice, _)| {
            found.iter().any(|(other, _)| {
                other.group == choice.group
                    && (other.height_m - choice.height_m).abs()
                        > opencad_geometry::POSITION_TOLERANCE_M * 10.
            })
        })
        .collect();
    let mut keep = usable.into_iter();
    found.retain(|_| keep.next().unwrap_or(false));
    found
}

fn state(
    doc: &OcadDocument,
    model: &PartModel,
    found: &[(LoftChoice, Section)],
) -> Result<LoftCreationState> {
    let target = current_body(doc, model).map(|(id, _)| id);
    Ok(LoftCreationState {
        document_id: doc.metadata.id.as_str().into(),
        revision: feature_tree(doc)?.revision,
        suggested_feature_id: free_feature_id(doc, "loft")?,
        max_sections: MAX_LOFT_SECTIONS,
        modes: if target.is_some() {
            vec![LoftMode::Join, LoftMode::Cut]
        } else {
            vec![LoftMode::NewBody]
        },
        target_name: target
            .as_ref()
            .and_then(|id| model.nodes.get(id))
            .map(|node| node.name.clone()),
        target_feature: target,
        sections: found.iter().map(|(choice, _)| choice.clone()).collect(),
    })
}

pub fn loft_creation_state_with_kernel<K: GeometryKernel>(
    doc: &OcadDocument,
    kernel: &K,
) -> Result<LoftCreationState> {
    let model = regenerated(doc, kernel)?;
    state(doc, &model, &choices(doc, &model))
}

pub fn inspect_document_loft_creation(path: &str) -> Result<LoftCreationState> {
    loft_creation_state_with_kernel(
        &read_ocad(path)?,
        &opencad_kernel_occt::OcctGeometryKernel::new(),
    )
}

/// The document with one appended loft, and that loft's patch.
fn candidate(
    doc: &OcadDocument,
    id: &str,
    name: &str,
    loft: LoftFeature,
) -> Result<(OcadDocument, DesignPatch)> {
    let patch = DesignPatch::new(vec![PatchOperation::AddFeature {
        node: FeatureNode::new(id, name, FeatureDefinition::Loft(loft)),
        position: FeaturePosition::end(),
    }])
    .with_revision_precondition(&document_design_state(doc))?;
    opencad_ai::ensure_patch_valid(&opencad_file::dry_run_patch_document(doc, &patch))?;
    let mut next = doc.clone();
    apply_patch_to_document(&mut next, &patch)?;
    Ok((next, patch))
}

pub fn plan_loft_create_with_kernel<K: GeometryKernel>(
    doc: &OcadDocument,
    create: &LoftCreate,
    kernel: &K,
) -> Result<LoftCreatePlan> {
    if create.document_id != doc.metadata.id.as_str()
        || create.revision != feature_tree(doc)?.revision
    {
        return Err(invalid("stale or foreign document"));
    }
    if create.name.trim().is_empty() {
        return Err(invalid("name is required"));
    }
    if !(2..=MAX_LOFT_SECTIONS).contains(&create.sections.len()) {
        return Err(invalid(&format!(
            "choose from 2 to {MAX_LOFT_SECTIONS} sections"
        )));
    }
    let model = regenerated(doc, kernel)?;
    let found = choices(doc, &model);
    let state = state(doc, &model, &found)?;
    if !state.modes.contains(&create.mode) {
        return Err(invalid(
            "make a new body only in a part without one; otherwise join or cut",
        ));
    }
    let chosen = create
        .sections
        .iter()
        .map(|wanted| {
            found
                .iter()
                .find(|(c, _)| {
                    c.sketch_feature == wanted.sketch_feature && c.profile_ref == wanted.profile_ref
                })
                .ok_or_else(|| invalid("choose current sections from the list"))
        })
        .collect::<Result<Vec<_>>>()?;
    let predicted = predict(&chosen.iter().map(|(_, s)| s).collect::<Vec<_>>())?;

    // First check the loft alone against the prediction.
    let id = &state.suggested_feature_id;
    let missing = || invalid("missing physical body");
    let mut loft = LoftFeature {
        sections: create
            .sections
            .iter()
            .map(|s| LoftSection {
                sketch_feature: s.sketch_feature.clone(),
                profile_ref: s.profile_ref.clone(),
            })
            .collect(),
        operation: ExtrudeOperation::NewBody,
        target_feature: None,
    };
    let (mut next, mut patch) = candidate(doc, id, &create.name, loft.clone())?;
    let mut after = regenerated(&next, kernel)?;
    let mut output = body(&after, id).ok_or_else(missing)?;
    let (loft_volume, loft_moment) = moments(kernel, &output)?;
    let reach = |output: &KernelBody| -> Result<f64> {
        let bounds = corner_bounds(kernel, output).ok_or_else(missing)?;
        Ok((0..3)
            .map(|i| bounds.min[i].abs().max(bounds.max[i].abs()))
            .fold(0., f64::max))
    };
    let agrees =
        |volume: f64, moment: [f64; 3], wanted: (f64, [f64; 3]), slack: f64, reach: f64| {
            (volume - wanted.0).abs() <= slack
                && (0..3).all(|i| (moment[i] - wanted.1[i]).abs() <= slack * reach)
        };
    let loft_reach = reach(&output)?;
    let shape_slack = predicted
        .iter()
        .find(|p| {
            agrees(
                loft_volume,
                loft_moment,
                (p.volume, p.moment),
                p.slack,
                loft_reach,
            )
        })
        .map(|p| p.slack)
        .ok_or_else(|| {
            invalid("the kernel's solid differs from the smooth surface through these sections")
        })?;

    // Then compare the combined body with the overlap, measured on its own.
    let (mut volume, mut changed) = (loft_volume, loft_volume);
    if let Some(target_id) = state
        .target_feature
        .filter(|_| create.mode != LoftMode::NewBody)
    {
        let target = body(&model, &target_id).ok_or_else(missing)?;
        let (target_volume, target_moment) = moments(kernel, &target)?;
        // Bodies that only touch have no common solid; the comparison below
        // refuses if a real overlap was missed.
        let (overlap, overlap_moment) = kernel
            .boolean(target, output.clone(), BooleanOp::Intersect)
            .and_then(|common| moments(kernel, &common))
            .unwrap_or((0., [0.; 3]));
        let slack = shape_slack + target_volume * TARGET_TOLERANCE;
        let (operation, sign) = match create.mode {
            LoftMode::Cut => (ExtrudeOperation::Cut, -1.),
            _ => (ExtrudeOperation::Join, 1.),
        };
        let (wanted_change, wanted_moment): (f64, [f64; 3]) = match create.mode {
            LoftMode::Cut => (overlap, overlap_moment),
            _ => (
                loft_volume - overlap,
                std::array::from_fn(|i| loft_moment[i] - overlap_moment[i]),
            ),
        };
        if wanted_change <= slack {
            return Err(invalid("the loft would not change the body"));
        }
        loft.operation = operation;
        loft.target_feature = Some(target_id);
        (next, patch) = candidate(doc, id, &create.name, loft)?;
        after = regenerated(&next, kernel).map_err(|error| {
            invalid(&format!(
                "the result is not one solid; the loft must touch the body and must not split it ({error})"
            ))
        })?;
        output = body(&after, id).ok_or_else(missing)?;
        let moment;
        (volume, moment) = moments(kernel, &output)?;
        let wanted = (
            target_volume + sign * wanted_change,
            std::array::from_fn(|i| target_moment[i] + sign * wanted_moment[i]),
        );
        if !agrees(
            volume,
            moment,
            wanted,
            slack,
            reach(&output)?.max(loft_reach),
        ) {
            return Err(invalid("the combined body differs from its parts"));
        }
        changed = wanted_change;
    }
    let evidence = verify_editor_document(&next, kernel)?;
    let mesh = kernel.tessellate(&output, &opencad_geometry::TessellationSettings::default())?;
    opencad_feature::seated_standard_hole::validate_owned_hole_mesh(&mesh)
        .map_err(|_| invalid("the result has no closed display mesh"))?;
    Ok(LoftCreatePlan {
        create: create.clone(),
        feature_id: id.clone(),
        sections: chosen.iter().map(|(c, _)| c.clone()).collect(),
        loft_volume_m3: loft_volume,
        changed_volume_m3: changed,
        volume_m3: volume,
        patch,
        evidence,
    })
}

pub fn apply_loft_create_with_kernel<K: GeometryKernel>(
    doc: &mut OcadDocument,
    create: &LoftCreate,
    history: &mut DocumentHistory,
    kernel: &K,
) -> Result<FeatureEditResult> {
    let plan = plan_loft_create_with_kernel(doc, create, kernel)?;
    commit(
        doc,
        &plan.patch,
        plan.evidence,
        history,
        "Create admitted loft",
    )
}

pub fn plan_document_loft_create(path: &str, create: &LoftCreate) -> Result<LoftCreatePlan> {
    let mut doc = read_ocad(path)?;
    let kernel = opencad_kernel_occt::OcctGeometryKernel::new();
    let mut plan = plan_loft_create_with_kernel(&doc, create, &kernel)?;
    apply_patch_to_document(&mut doc, &plan.patch)?;
    plan.evidence = verify_editor_document_native(&doc)?;
    Ok(plan)
}

pub fn apply_document_loft_create(
    path: &str,
    create: &LoftCreate,
    history: Option<DocumentHistory>,
) -> Result<FeatureEditResult> {
    let mut doc = read_ocad(path)?;
    let kernel = opencad_kernel_occt::OcctGeometryKernel::new();
    let mut history = history.unwrap_or_default();
    let result = apply_loft_create_with_kernel(&mut doc, create, &mut history, &kernel)?;
    publish(path, &doc, &create.document_id, &create.revision)?;
    Ok(result)
}
