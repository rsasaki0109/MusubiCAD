//! ADR-125: verified sweeps of a sketched section along a sketched path.
use crate::edge_creation::{
    commit, current_body, free_feature_id, publish, regenerated, SharedPart,
};
use crate::editor::{
    feature_tree, verify_editor_document_native, EditorEvidence, FeatureEditResult,
};
use crate::loft_shape::placement;
use crate::predicted_solid::{verified_solid, Predicted, Request};
use opencad_ai::DesignPatch;
use opencad_core::{OpenCadError, Result};
use opencad_feature::{
    path_to_solved, profile_to_solved, FeatureDefinition, PartModel, SweepFeature,
};
use opencad_file::{apply_patch_to_document, read_ocad, DocumentHistory, OcadDocument};
use opencad_geometry::{GeometryKernel, SolvedSketch, SweepShape};
use opencad_sketch::{workplane::Workplane, Sketch};
use serde::{Deserialize, Serialize};

pub use crate::loft_creation::LoftMode as SweepMode;

/// Allowed difference in volume, relative to the predicted volume.
const SHAPE_TOLERANCE: f64 = 1e-6;

/// A closed outline that stands square on the start of an open path.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SweepChoice {
    pub sketch_feature: String,
    pub sketch_name: String,
    pub profile_ref: String,
    pub path_sketch_feature: String,
    pub path_name: String,
    pub length_m: f64,
    pub start_m: [f64; 3],
    pub end_m: [f64; 3],
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SweepCreationState {
    pub document_id: String,
    pub revision: String,
    pub suggested_feature_id: String,
    pub modes: Vec<SweepMode>,
    /// Current body for `join` and `cut`.
    pub target_feature: Option<String>,
    pub target_name: Option<String>,
    pub choices: Vec<SweepChoice>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SweepCreate {
    pub document_id: String,
    pub revision: String,
    pub sketch_feature: String,
    pub profile_ref: String,
    pub path_sketch_feature: String,
    pub mode: SweepMode,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SweepCreatePlan {
    pub create: SweepCreate,
    pub feature_id: String,
    pub choice: SweepChoice,
    /// Volume of the sweep alone.
    pub sweep_volume_m3: f64,
    /// Volume added to or removed from the part.
    pub changed_volume_m3: f64,
    pub volume_m3: f64,
    pub patch: DesignPatch,
    pub evidence: EditorEvidence,
}

fn invalid(message: &str) -> OpenCadError {
    OpenCadError::validation(format!("sweep creation: {message}"))
}

/// Active sketches that belong to exactly one sketch feature.
fn sketches<'a>(doc: &OcadDocument, model: &'a PartModel) -> Vec<(String, String, &'a Sketch)> {
    doc.feature_graph
        .ordered_ids()
        .iter()
        .filter_map(|id| {
            let node = model.nodes.get(id).filter(|node| !node.suppressed)?;
            let FeatureDefinition::Sketch(owner) = &node.definition else {
                return None;
            };
            let owners = doc
                .feature_nodes
                .iter()
                .filter(|f| matches!(&f.definition, FeatureDefinition::Sketch(s) if s.sketch_id == owner.sketch_id))
                .count();
            let sketch = model.sketches.get(&owner.sketch_id)?;
            (owners == 1).then(|| (id.clone(), node.name.clone(), sketch))
        })
        .collect()
}

fn choices(doc: &OcadDocument, model: &PartModel) -> Vec<(SweepChoice, SweepShape)> {
    let sketches = sketches(doc, model);
    let mut found = Vec::new();
    for (feature, name, sketch) in &sketches {
        let Some(across) = placement(model, &sketch.workplane) else {
            continue;
        };
        // The plane is resolved separately, so a datum plane is no obstacle.
        let mut flat = (*sketch).clone();
        flat.workplane = Workplane::xy();
        for profile_ref in sketch
            .profiles
            .iter()
            .filter(|p| p.is_closed())
            .filter_map(|p| p.profile_ref.as_deref())
        {
            let Ok(profile) = profile_to_solved(&flat, profile_ref) else {
                continue;
            };
            let section = SolvedSketch {
                placement: Some(across),
                ..profile
            };
            for (path_feature, path_name, path_sketch) in &sketches {
                if path_feature == feature {
                    continue;
                }
                let Some(sweep) = placement(model, &path_sketch.workplane)
                    .and_then(|plane| path_to_solved(path_sketch, &section, plane).ok())
                    .and_then(|path| SweepShape::new(&section, &path).ok())
                    .filter(SweepShape::starts_square)
                else {
                    continue;
                };
                let [start_m, end_m] = sweep.ends_m();
                found.push((
                    SweepChoice {
                        sketch_feature: feature.clone(),
                        sketch_name: name.clone(),
                        profile_ref: profile_ref.into(),
                        path_sketch_feature: path_feature.clone(),
                        path_name: path_name.clone(),
                        length_m: sweep.length_m(),
                        start_m,
                        end_m,
                    },
                    sweep,
                ));
            }
        }
    }
    found
}

fn state(
    doc: &OcadDocument,
    model: &PartModel,
    found: &[(SweepChoice, SweepShape)],
) -> Result<SweepCreationState> {
    let target = current_body(doc, model).map(|(id, _)| id);
    Ok(SweepCreationState {
        document_id: doc.metadata.id.as_str().into(),
        revision: feature_tree(doc)?.revision,
        suggested_feature_id: free_feature_id(doc, "sweep")?,
        modes: if target.is_some() {
            vec![SweepMode::Join, SweepMode::Cut]
        } else {
            vec![SweepMode::NewBody]
        },
        target_name: target
            .as_ref()
            .and_then(|id| model.nodes.get(id))
            .map(|node| node.name.clone()),
        target_feature: target,
        choices: found.iter().map(|(choice, _)| choice.clone()).collect(),
    })
}

pub fn sweep_creation_state_with_kernel<K: GeometryKernel>(
    doc: &OcadDocument,
    kernel: &K,
) -> Result<SweepCreationState> {
    form_state(&SharedPart::new(doc, kernel))
}

pub(crate) fn form_state<K: GeometryKernel>(part: &SharedPart<K>) -> Result<SweepCreationState> {
    let model = part.model()?;
    state(part.doc, model, &choices(part.doc, model))
}

pub fn inspect_document_sweep_creation(path: &str) -> Result<SweepCreationState> {
    sweep_creation_state_with_kernel(
        &read_ocad(path)?,
        &opencad_kernel_occt::OcctGeometryKernel::new(),
    )
}

pub fn plan_sweep_create_with_kernel<K: GeometryKernel>(
    doc: &OcadDocument,
    create: &SweepCreate,
    kernel: &K,
) -> Result<SweepCreatePlan> {
    if create.document_id != doc.metadata.id.as_str()
        || create.revision != feature_tree(doc)?.revision
    {
        return Err(invalid("stale or foreign document"));
    }
    if create.name.trim().is_empty() {
        return Err(invalid("name is required"));
    }
    let model = regenerated(doc, kernel)?;
    let found = choices(doc, &model);
    let state = state(doc, &model, &found)?;
    if !state.modes.contains(&create.mode) {
        return Err(invalid(
            "make a new body only in a part without one; otherwise join or cut",
        ));
    }
    let (choice, sweep) = found
        .iter()
        .find(|(c, _)| {
            c.sketch_feature == create.sketch_feature
                && c.profile_ref == create.profile_ref
                && c.path_sketch_feature == create.path_sketch_feature
        })
        .ok_or_else(|| invalid("choose a current outline and path from the list"))?;
    let (volume, moment) = sweep.volume_and_moment()?;
    let predicted = [Predicted {
        volume,
        moment,
        slack: volume * SHAPE_TOLERANCE,
    }];
    let id = state.suggested_feature_id;
    let solid = verified_solid(
        doc,
        &model,
        kernel,
        &Request {
            noun: "sweep",
            id: &id,
            name: &create.name,
            mode: create.mode,
            predicted: &predicted,
        },
        |operation, target_feature| {
            FeatureDefinition::Sweep(SweepFeature {
                sketch_feature: create.sketch_feature.clone(),
                profile_ref: create.profile_ref.clone(),
                path_sketch_feature: create.path_sketch_feature.clone(),
                operation,
                target_feature,
            })
        },
    )?;
    Ok(SweepCreatePlan {
        create: create.clone(),
        feature_id: id,
        choice: choice.clone(),
        sweep_volume_m3: solid.own_volume,
        changed_volume_m3: solid.changed_volume,
        volume_m3: solid.volume,
        patch: solid.patch,
        evidence: solid.evidence,
    })
}

pub fn apply_sweep_create_with_kernel<K: GeometryKernel>(
    doc: &mut OcadDocument,
    create: &SweepCreate,
    history: &mut DocumentHistory,
    kernel: &K,
) -> Result<FeatureEditResult> {
    let plan = plan_sweep_create_with_kernel(doc, create, kernel)?;
    commit(
        doc,
        &plan.patch,
        plan.evidence,
        history,
        "Create admitted sweep",
    )
}

pub fn plan_document_sweep_create(path: &str, create: &SweepCreate) -> Result<SweepCreatePlan> {
    let mut doc = read_ocad(path)?;
    let kernel = opencad_kernel_occt::OcctGeometryKernel::new();
    let mut plan = plan_sweep_create_with_kernel(&doc, create, &kernel)?;
    apply_patch_to_document(&mut doc, &plan.patch)?;
    plan.evidence = verify_editor_document_native(&doc)?;
    Ok(plan)
}

pub fn apply_document_sweep_create(
    path: &str,
    create: &SweepCreate,
    history: Option<DocumentHistory>,
) -> Result<FeatureEditResult> {
    let mut doc = read_ocad(path)?;
    let kernel = opencad_kernel_occt::OcctGeometryKernel::new();
    let mut history = history.unwrap_or_default();
    let result = apply_sweep_create_with_kernel(&mut doc, create, &mut history, &kernel)?;
    publish(path, &doc, &create.document_id, &create.revision)?;
    Ok(result)
}
