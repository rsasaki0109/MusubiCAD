//! ADR-117: backend-owned edge choices and verified constant-radius fillets.
use crate::edge_creation::SharedPart;
use crate::edge_creation::{self as shared, EdgeChoice, EdgeCreate, EdgeCut, EdgeState};
pub use crate::edge_creation::{BodyCorner, BodySide, EdgeSelection as FilletSelection};
use crate::editor::{EditorEvidence, FeatureEditResult};
use opencad_ai::DesignPatch;
use opencad_core::Result;
use opencad_file::{read_ocad, DocumentHistory, OcadDocument};
use opencad_geometry::GeometryKernel;
use serde::{Deserialize, Serialize};

const CUT: EdgeCut = EdgeCut::Round;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FilletChoice {
    pub selection: FilletSelection,
    pub target_feature: String,
    pub target_name: String,
    /// Total length of the selected edges.
    pub length_m: f64,
    /// Centre of the edge or face.
    pub center_m: [f64; 3],
    /// The radius must stay below this. Other geometry can limit it further.
    pub radius_limit_m: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FilletCreationState {
    pub document_id: String,
    pub revision: String,
    pub suggested_feature_id: String,
    pub choices: Vec<FilletChoice>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FilletCreate {
    pub document_id: String,
    pub revision: String,
    pub selection: FilletSelection,
    /// Explicit length units or length parameter names.
    pub radius: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FilletCreatePlan {
    pub create: FilletCreate,
    pub feature_id: String,
    pub choice: FilletChoice,
    /// Semantic reference used, and whether this patch adds it.
    pub reference_id: String,
    pub adds_reference: bool,
    pub radius_m: f64,
    pub removed_volume_m3: f64,
    pub volume_m3: f64,
    pub patch: DesignPatch,
    pub evidence: EditorEvidence,
}

impl From<EdgeChoice> for FilletChoice {
    fn from(choice: EdgeChoice) -> Self {
        Self {
            selection: choice.selection,
            target_feature: choice.target_feature,
            target_name: choice.target_name,
            length_m: choice.length_m,
            center_m: choice.center_m,
            radius_limit_m: choice.limit_m,
        }
    }
}

impl From<EdgeState> for FilletCreationState {
    fn from(state: EdgeState) -> Self {
        Self {
            document_id: state.document_id,
            revision: state.revision,
            suggested_feature_id: state.suggested_feature_id,
            choices: state.choices.into_iter().map(Into::into).collect(),
        }
    }
}

impl FilletCreate {
    fn shared(&self) -> EdgeCreate<'_> {
        EdgeCreate {
            document_id: &self.document_id,
            revision: &self.revision,
            selection: self.selection,
            size: &self.radius,
            name: &self.name,
        }
    }

    fn reviewed(&self, plan: shared::EdgePlan) -> FilletCreatePlan {
        FilletCreatePlan {
            create: self.clone(),
            feature_id: plan.feature_id,
            choice: plan.choice.into(),
            reference_id: plan.reference_id,
            adds_reference: plan.adds_reference,
            radius_m: plan.size_m,
            removed_volume_m3: plan.removed_volume_m3,
            volume_m3: plan.volume_m3,
            patch: plan.patch,
            evidence: plan.evidence,
        }
    }
}

pub fn fillet_creation_state_with_kernel<K: GeometryKernel>(
    doc: &OcadDocument,
    kernel: &K,
) -> Result<FilletCreationState> {
    form_state(&SharedPart::new(doc, kernel))
}

pub(crate) fn form_state<K: GeometryKernel>(part: &SharedPart<K>) -> Result<FilletCreationState> {
    shared::state(CUT, part).map(Into::into)
}

pub fn inspect_document_fillet_creation(path: &str) -> Result<FilletCreationState> {
    fillet_creation_state_with_kernel(
        &read_ocad(path)?,
        &opencad_kernel_occt::OcctGeometryKernel::new(),
    )
}

pub fn plan_fillet_create_with_kernel<K: GeometryKernel>(
    doc: &OcadDocument,
    create: &FilletCreate,
    kernel: &K,
) -> Result<FilletCreatePlan> {
    shared::plan(CUT, doc, &create.shared(), kernel).map(|plan| create.reviewed(plan))
}

pub fn apply_fillet_create_with_kernel<K: GeometryKernel>(
    doc: &mut OcadDocument,
    create: &FilletCreate,
    history: &mut DocumentHistory,
    kernel: &K,
) -> Result<FeatureEditResult> {
    shared::apply(CUT, doc, &create.shared(), history, kernel)
}

pub fn plan_document_fillet_create(path: &str, create: &FilletCreate) -> Result<FilletCreatePlan> {
    shared::plan_document(CUT, path, &create.shared()).map(|plan| create.reviewed(plan))
}

pub fn apply_document_fillet_create(
    path: &str,
    create: &FilletCreate,
    history: Option<DocumentHistory>,
) -> Result<FeatureEditResult> {
    shared::apply_document(CUT, path, &create.shared(), history)
}
