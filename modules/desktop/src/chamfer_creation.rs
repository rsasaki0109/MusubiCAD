//! ADR-118: backend-owned edge choices and verified equal-distance chamfers.
use crate::edge_creation::SharedPart;
use crate::edge_creation::{self as shared, EdgeChoice, EdgeCreate, EdgeCut, EdgeState};
pub use crate::edge_creation::{BodyCorner, BodySide, EdgeSelection as ChamferSelection};
use crate::editor::{EditorEvidence, FeatureEditResult};
use opencad_ai::DesignPatch;
use opencad_core::Result;
use opencad_file::{read_ocad, DocumentHistory, OcadDocument};
use opencad_geometry::GeometryKernel;
use serde::{Deserialize, Serialize};

const CUT: EdgeCut = EdgeCut::Bevel;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChamferChoice {
    pub selection: ChamferSelection,
    pub target_feature: String,
    pub target_name: String,
    /// Total length of the selected edges.
    pub length_m: f64,
    /// Centre of the edge or face.
    pub center_m: [f64; 3],
    /// The distance must stay below this. Other geometry can limit it further.
    pub distance_limit_m: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChamferCreationState {
    pub document_id: String,
    pub revision: String,
    pub suggested_feature_id: String,
    pub choices: Vec<ChamferChoice>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChamferCreate {
    pub document_id: String,
    pub revision: String,
    pub selection: ChamferSelection,
    /// Explicit length units or length parameter names.
    pub distance: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChamferCreatePlan {
    pub create: ChamferCreate,
    pub feature_id: String,
    pub choice: ChamferChoice,
    /// Semantic reference used, and whether this patch adds it.
    pub reference_id: String,
    pub adds_reference: bool,
    pub distance_m: f64,
    pub removed_volume_m3: f64,
    pub volume_m3: f64,
    pub patch: DesignPatch,
    pub evidence: EditorEvidence,
}

impl From<EdgeChoice> for ChamferChoice {
    fn from(choice: EdgeChoice) -> Self {
        Self {
            selection: choice.selection,
            target_feature: choice.target_feature,
            target_name: choice.target_name,
            length_m: choice.length_m,
            center_m: choice.center_m,
            distance_limit_m: choice.limit_m,
        }
    }
}

impl From<EdgeState> for ChamferCreationState {
    fn from(state: EdgeState) -> Self {
        Self {
            document_id: state.document_id,
            revision: state.revision,
            suggested_feature_id: state.suggested_feature_id,
            choices: state.choices.into_iter().map(Into::into).collect(),
        }
    }
}

impl ChamferCreate {
    fn shared(&self) -> EdgeCreate<'_> {
        EdgeCreate {
            document_id: &self.document_id,
            revision: &self.revision,
            selection: self.selection,
            size: &self.distance,
            name: &self.name,
        }
    }

    fn reviewed(&self, plan: shared::EdgePlan) -> ChamferCreatePlan {
        ChamferCreatePlan {
            create: self.clone(),
            feature_id: plan.feature_id,
            choice: plan.choice.into(),
            reference_id: plan.reference_id,
            adds_reference: plan.adds_reference,
            distance_m: plan.size_m,
            removed_volume_m3: plan.removed_volume_m3,
            volume_m3: plan.volume_m3,
            patch: plan.patch,
            evidence: plan.evidence,
        }
    }
}

pub fn chamfer_creation_state_with_kernel<K: GeometryKernel>(
    doc: &OcadDocument,
    kernel: &K,
) -> Result<ChamferCreationState> {
    form_state(&SharedPart::new(doc, kernel))
}

pub(crate) fn form_state<K: GeometryKernel>(part: &SharedPart<K>) -> Result<ChamferCreationState> {
    shared::state(CUT, part).map(Into::into)
}

pub fn inspect_document_chamfer_creation(path: &str) -> Result<ChamferCreationState> {
    chamfer_creation_state_with_kernel(
        &read_ocad(path)?,
        &opencad_kernel_occt::OcctGeometryKernel::new(),
    )
}

pub fn plan_chamfer_create_with_kernel<K: GeometryKernel>(
    doc: &OcadDocument,
    create: &ChamferCreate,
    kernel: &K,
) -> Result<ChamferCreatePlan> {
    shared::plan(CUT, doc, &create.shared(), kernel).map(|plan| create.reviewed(plan))
}

pub fn apply_chamfer_create_with_kernel<K: GeometryKernel>(
    doc: &mut OcadDocument,
    create: &ChamferCreate,
    history: &mut DocumentHistory,
    kernel: &K,
) -> Result<FeatureEditResult> {
    shared::apply(CUT, doc, &create.shared(), history, kernel)
}

pub fn plan_document_chamfer_create(
    path: &str,
    create: &ChamferCreate,
) -> Result<ChamferCreatePlan> {
    shared::plan_document(CUT, path, &create.shared()).map(|plan| create.reviewed(plan))
}

pub fn apply_document_chamfer_create(
    path: &str,
    create: &ChamferCreate,
    history: Option<DocumentHistory>,
) -> Result<FeatureEditResult> {
    shared::apply_document(CUT, path, &create.shared(), history)
}
