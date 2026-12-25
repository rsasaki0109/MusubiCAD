//! Reviewed creation of offset construction planes (ADR-124).
use crate::edge_creation::{commit, free_feature_id, publish, signed_length, POSITION_TOLERANCE_M};
use crate::editor::{
    feature_tree, verify_editor_document, verify_editor_document_native, EditorEvidence,
    FeatureEditResult,
};
use crate::sketch_creation::supplied_choice;
use crate::sketch_workplanes::{
    admitted_datum_planes_with_kernel, resolved_frame, DatumPlaneChoice, ResolvedSketchFrame,
};
use opencad_ai::{DesignPatch, FeaturePosition, PatchOperation};
use opencad_core::{Length, OpenCadError, Result};
use opencad_feature::{datum::DatumPlaneFeature, FeatureDefinition, FeatureNode};
use opencad_file::{
    apply_patch_to_document, document_design_state, read_ocad, DocumentHistory, OcadDocument,
};
use opencad_geometry::GeometryKernel;
use opencad_sketch::{GlobalPlane, Workplane};
use serde::{Deserialize, Serialize};

/// Allowed difference between unit axes.
const AXIS_TOLERANCE: f64 = 1e-9;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GlobalPlaneChoice {
    pub plane: GlobalPlane,
    pub frame: ResolvedSketchFrame,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlaneCreationState {
    pub document_id: String,
    pub revision: String,
    pub suggested_feature_id: String,
    pub planes: Vec<GlobalPlaneChoice>,
    pub datum_planes: Vec<DatumPlaneChoice>,
}

/// Exactly one of `plane` and `datum_plane` names the base.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlaneCreate {
    pub document_id: String,
    pub revision: String,
    #[serde(
        default,
        deserialize_with = "supplied_choice",
        skip_serializing_if = "Option::is_none"
    )]
    pub plane: Option<GlobalPlane>,
    #[serde(
        default,
        deserialize_with = "supplied_choice",
        skip_serializing_if = "Option::is_none"
    )]
    pub datum_plane: Option<String>,
    /// Signed distance along the base normal, with units or length parameters.
    pub offset_expr: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlaneCreatePlan {
    pub create: PlaneCreate,
    pub feature_id: String,
    pub offset_m: f64,
    pub frame: ResolvedSketchFrame,
    pub patch: DesignPatch,
    pub evidence: EditorEvidence,
}

fn invalid(message: &str) -> OpenCadError {
    OpenCadError::validation(format!("plane creation refused: {message}"))
}

pub fn plane_creation_state_with_kernel<K: GeometryKernel>(
    doc: &OcadDocument,
    kernel: &K,
) -> Result<PlaneCreationState> {
    Ok(PlaneCreationState {
        document_id: doc.metadata.id.as_str().into(),
        revision: feature_tree(doc)?.revision,
        suggested_feature_id: free_feature_id(doc, "plane")?,
        planes: [GlobalPlane::XY, GlobalPlane::XZ, GlobalPlane::YZ]
            .into_iter()
            .map(|plane| {
                Ok(GlobalPlaneChoice {
                    plane,
                    frame: resolved_frame(&Workplane::Global { plane })?,
                })
            })
            .collect::<Result<_>>()?,
        datum_planes: admitted_datum_planes_with_kernel(doc, kernel)?,
    })
}

pub fn inspect_document_plane_creation(path: &str) -> Result<PlaneCreationState> {
    plane_creation_state_with_kernel(
        &read_ocad(path)?,
        &opencad_kernel_occt::OcctGeometryKernel::new(),
    )
}

pub fn plan_plane_create_with_kernel<K: GeometryKernel>(
    doc: &OcadDocument,
    create: &PlaneCreate,
    kernel: &K,
) -> Result<PlaneCreatePlan> {
    if create.document_id != doc.metadata.id.as_str()
        || create.revision != feature_tree(doc)?.revision
    {
        return Err(invalid("stale or foreign document"));
    }
    if create.name.trim().is_empty() {
        return Err(invalid("name is required"));
    }
    let state = plane_creation_state_with_kernel(doc, kernel)?;
    let chosen = match (&create.plane, &create.datum_plane) {
        (Some(plane), None) => state
            .planes
            .iter()
            .find(|c| c.plane == *plane)
            .map(|c| (Workplane::Global { plane: *plane }, &c.frame)),
        (None, Some(id)) => state
            .datum_planes
            .iter()
            .find(|c| &c.feature_id == id)
            .map(|c| {
                (
                    Workplane::DatumPlane {
                        feature_id: id.clone(),
                    },
                    &c.frame,
                )
            }),
        _ => None,
    };
    let (base, from) =
        chosen.ok_or_else(|| invalid("choose exactly one global or listed datum plane"))?;
    let offset = signed_length(doc, &create.offset_expr, |message| {
        invalid(&format!("the offset {message}"))
    })?;
    if offset.abs() <= POSITION_TOLERANCE_M {
        return Err(invalid("the offset must not be zero"));
    }
    let id = &state.suggested_feature_id;
    let patch = DesignPatch::new(vec![PatchOperation::AddFeature {
        node: FeatureNode::new(
            id,
            &create.name,
            FeatureDefinition::DatumPlane(DatumPlaneFeature {
                base,
                offset: Length::from_meters(offset),
                offset_expr: Some(create.offset_expr.clone()),
            }),
        ),
        position: FeaturePosition::end(),
    }])
    .with_revision_precondition(&document_design_state(doc))?;
    opencad_ai::ensure_patch_valid(&opencad_file::dry_run_patch_document(doc, &patch))?;
    let mut next = doc.clone();
    apply_patch_to_document(&mut next, &patch)?;

    // The regenerated plane must be the base moved along its normal, unturned.
    let frame = admitted_datum_planes_with_kernel(&next, kernel)?
        .into_iter()
        .find(|c| &c.feature_id == id)
        .ok_or_else(|| invalid("the new plane is unavailable after regeneration"))?
        .frame;
    let near = |a: [f64; 3], b: [f64; 3], tolerance: f64| {
        a.iter().zip(b).all(|(a, b)| (a - b).abs() <= tolerance)
    };
    let origin = std::array::from_fn(|i| from.origin_m[i] + from.normal[i] * offset);
    if !near(frame.origin_m, origin, POSITION_TOLERANCE_M)
        || !near(frame.x_axis, from.x_axis, AXIS_TOLERANCE)
        || !near(frame.y_axis, from.y_axis, AXIS_TOLERANCE)
        || !near(frame.normal, from.normal, AXIS_TOLERANCE)
    {
        return Err(invalid("the new plane is not the base moved by the offset"));
    }
    let evidence = verify_editor_document(&next, kernel)?;
    Ok(PlaneCreatePlan {
        create: create.clone(),
        feature_id: id.clone(),
        offset_m: offset,
        frame,
        patch,
        evidence,
    })
}

pub fn apply_plane_create_with_kernel<K: GeometryKernel>(
    doc: &mut OcadDocument,
    create: &PlaneCreate,
    history: &mut DocumentHistory,
    kernel: &K,
) -> Result<FeatureEditResult> {
    let plan = plan_plane_create_with_kernel(doc, create, kernel)?;
    commit(
        doc,
        &plan.patch,
        plan.evidence,
        history,
        "Create offset plane",
    )
}

pub fn plan_document_plane_create(path: &str, create: &PlaneCreate) -> Result<PlaneCreatePlan> {
    let mut doc = read_ocad(path)?;
    let kernel = opencad_kernel_occt::OcctGeometryKernel::new();
    let mut plan = plan_plane_create_with_kernel(&doc, create, &kernel)?;
    apply_patch_to_document(&mut doc, &plan.patch)?;
    plan.evidence = verify_editor_document_native(&doc)?;
    Ok(plan)
}

pub fn apply_document_plane_create(
    path: &str,
    create: &PlaneCreate,
    history: Option<DocumentHistory>,
) -> Result<FeatureEditResult> {
    let mut doc = read_ocad(path)?;
    let kernel = opencad_kernel_occt::OcctGeometryKernel::new();
    let mut history = history.unwrap_or_default();
    let result = apply_plane_create_with_kernel(&mut doc, create, &mut history, &kernel)?;
    publish(path, &doc, &create.document_id, &create.revision)?;
    Ok(result)
}
