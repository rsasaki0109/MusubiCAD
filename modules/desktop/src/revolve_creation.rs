//! ADR-116: backend-owned rectangle/axis choices and verified revolve creation.
use crate::editor::{
    feature_tree, verify_editor_document, verify_editor_document_native, EditorEvidence,
    FeatureEditResult,
};
use opencad_ai::{DesignPatch, FeaturePosition, PatchOperation};
use opencad_core::{OpenCadError, Result};
use opencad_feature::{
    datum::DatumGeometry, profile_to_solved, revolve::profile_plane_for_workplane,
    FeatureDefinition, FeatureNode, FeatureRegistry, PartModel, RevolveFeature,
};
use opencad_file::{
    apply_patch_to_document, apply_patch_with_history, document_design_state, read_ocad,
    write_ocad, DocumentHistory, DocumentHistoryState, OcadDocument,
};
use opencad_geometry::{
    BoundingBox, GeometryKernel, ProfileSegment, RectangularRevolveGeometry, RevolveInput,
    RevolveOperation, POSITION_TOLERANCE_M,
};
use serde::{Deserialize, Serialize};
use std::f64::consts::TAU;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum GlobalAxis {
    X,
    Y,
    Z,
}

/// Source identity of the rotation axis. The sweep is right-handed about its
/// direction, so `reversed` selects the other side for a partial turn.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum RevolveAxis {
    /// A global axis through the origin.
    Global { axis: GlobalAxis, reversed: bool },
    /// An existing datum axis, kept as a live dependency.
    Datum { feature_id: String },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RevolveChoice {
    pub sketch_feature: String,
    pub sketch_name: String,
    pub profile_ref: String,
    pub axis: RevolveAxis,
    pub axis_name: String,
    pub axis_origin_m: [f64; 3],
    pub axis_direction: [f64; 3],
    pub inner_radius_m: f64,
    pub outer_radius_m: f64,
    pub height_m: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RevolveCreationState {
    pub document_id: String,
    pub revision: String,
    pub suggested_feature_id: String,
    pub choices: Vec<RevolveChoice>,
}

/// Transport intent. No cached axis frame, radius or kernel identity is accepted.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RevolveCreate {
    pub document_id: String,
    pub revision: String,
    pub sketch_feature: String,
    pub profile_ref: String,
    pub axis: RevolveAxis,
    /// Explicit angle units or angle parameter names; above 0 and at most 360 deg.
    pub angle: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RevolveCreatePlan {
    pub create: RevolveCreate,
    pub feature_id: String,
    pub choice: RevolveChoice,
    pub angle_rad: f64,
    pub full_turn: bool,
    pub volume_m3: f64,
    pub bounds_m: BoundingBox,
    pub patch: DesignPatch,
    pub evidence: EditorEvidence,
}

fn invalid(message: &str) -> OpenCadError {
    OpenCadError::validation(format!("revolve creation: {message}"))
}

fn regenerated<K: GeometryKernel>(doc: &OcadDocument, kernel: &K) -> Result<PartModel> {
    let mut model = doc.clone().into_part_model();
    model.regenerate(
        kernel,
        &FeatureRegistry::with_defaults(),
        Some(&doc.parameters),
        Some(&doc.semantic_refs),
    )?;
    Ok(model)
}

/// Solved corners keep a residue far below the 1 nm position tolerance. Return
/// the rectangle aligned with the sketch axes within that tolerance, plus the
/// largest corner displacement (m). This is a measuring reference only: source
/// and kernel input keep the solved corners.
fn reference_rectangle(points: &[[f64; 2]]) -> Option<(Vec<[f64; 2]>, f64)> {
    if points.len() != 4 {
        return None;
    }
    let mut aligned = points.to_vec();
    let mut displacement = 0_f64;
    let mut shared = [None; 4];
    for i in 0..4 {
        let j = (i + 1) % 4;
        let coord =
            (0..2).find(|&c| (points[i][c] - points[j][c]).abs() <= POSITION_TOLERANCE_M)?;
        let mean = (points[i][coord] + points[j][coord]) / 2.;
        displacement = displacement.max((points[i][coord] - mean).abs());
        aligned[i][coord] = mean;
        aligned[j][coord] = mean;
        shared[i] = Some(coord);
    }
    // Neighbouring edges must run along different sketch axes.
    (0..4)
        .all(|i| shared[i] != shared[(i + 1) % 4])
        .then_some((aligned, displacement))
}

/// ADR-112 geometry of one regenerated profile about one axis, and how far (m)
/// its reference corners lie from the solved ones.
fn admitted_geometry(
    model: &PartModel,
    sketch_feature: &str,
    profile_ref: &str,
    axis_origin_m: [f64; 3],
    axis_direction_m: [f64; 3],
    angle_rad: f64,
) -> Result<(RectangularRevolveGeometry, f64)> {
    let Some(FeatureDefinition::Sketch(owner)) =
        model.nodes.get(sketch_feature).map(|n| &n.definition)
    else {
        return Err(invalid("missing profile sketch"));
    };
    let sketch = model
        .sketches
        .get(&owner.sketch_id)
        .ok_or_else(|| invalid("missing profile sketch"))?;
    let mut solved = profile_to_solved(sketch, profile_ref)?;
    let mut displacement = 0.;
    if solved
        .segments
        .iter()
        .all(|s| matches!(s, ProfileSegment::Line { .. }))
    {
        if let Some((points, moved)) = reference_rectangle(&solved.points) {
            if moved > 0. {
                solved.points = points;
                solved.segments.clear();
                displacement = moved;
            }
        }
    }
    let geometry = RectangularRevolveGeometry::from_input(&RevolveInput {
        sketch: solved,
        profile_plane: profile_plane_for_workplane(&sketch.workplane)?,
        axis_origin_m,
        axis_direction_m,
        angle_rad,
        operation: RevolveOperation::NewBody,
        target: None,
    })?;
    Ok((geometry, displacement))
}

pub fn revolve_creation_state_with_kernel<K: GeometryKernel>(
    doc: &OcadDocument,
    kernel: &K,
) -> Result<RevolveCreationState> {
    let tree = feature_tree(doc)?;
    let n = (1..=doc.feature_nodes.len().saturating_add(1))
        .find(|n| {
            !doc.feature_nodes
                .iter()
                .any(|f| f.id == format!("feature:revolve_{n}"))
        })
        .ok_or_else(|| invalid("no free feature identity"))?;
    let mut state = RevolveCreationState {
        document_id: doc.metadata.id.as_str().into(),
        revision: tree.revision,
        suggested_feature_id: format!("feature:revolve_{n}"),
        choices: Vec::new(),
    };
    if !doc
        .feature_nodes
        .iter()
        .any(|n| !n.suppressed && matches!(n.definition, FeatureDefinition::Sketch(_)))
    {
        return Ok(state);
    }
    opencad_ai::ensure_patch_valid(&opencad_file::dry_run_patch_document(
        doc,
        &DesignPatch::default(),
    ))?;
    let model = regenerated(doc, kernel)?;
    // A new body would replace the active one instead of combining with it.
    if model.outputs.values().any(|o| o.body.is_some()) {
        return Ok(state);
    }

    let mut axes = Vec::new();
    for (axis, name, unit) in [
        (GlobalAxis::X, "X", [1., 0., 0.]),
        (GlobalAxis::Y, "Y", [0., 1., 0.]),
        (GlobalAxis::Z, "Z", [0., 0., 1.]),
    ] {
        for reversed in [false, true] {
            let (sign, label) = if reversed { (-1., "-") } else { (1., "+") };
            axes.push((
                RevolveAxis::Global { axis, reversed },
                format!("Global {label}{name}"),
                [0.; 3],
                unit.map(|v: f64| if v == 0. { 0. } else { v * sign }),
            ));
        }
    }
    for id in doc.feature_graph.ordered_ids() {
        let node = &model.nodes[id];
        if node.suppressed {
            continue;
        }
        if let Some(DatumGeometry::Axis {
            origin_m,
            direction,
        }) = model.outputs.get(id).and_then(|o| o.datum.as_ref())
        {
            axes.push((
                RevolveAxis::Datum {
                    feature_id: id.clone(),
                },
                node.name.clone(),
                *origin_m,
                *direction,
            ));
        }
    }

    for id in doc.feature_graph.ordered_ids() {
        let node = &model.nodes[id];
        let FeatureDefinition::Sketch(owner) = &node.definition else {
            continue;
        };
        let owners = doc
            .feature_nodes
            .iter()
            .filter(|f| {
                matches!(&f.definition, FeatureDefinition::Sketch(s) if s.sketch_id == owner.sketch_id)
            })
            .count();
        if node.suppressed || owners != 1 {
            continue;
        }
        let Some(sketch) = model.sketches.get(&owner.sketch_id) else {
            continue;
        };
        for profile_ref in sketch
            .profiles
            .iter()
            .filter_map(|p| p.profile_ref.as_deref())
        {
            for (axis, axis_name, origin, direction) in &axes {
                let Ok((geometry, _)) =
                    admitted_geometry(&model, id, profile_ref, *origin, *direction, TAU)
                else {
                    continue;
                };
                state.choices.push(RevolveChoice {
                    sketch_feature: id.clone(),
                    sketch_name: node.name.clone(),
                    profile_ref: profile_ref.into(),
                    axis: axis.clone(),
                    axis_name: axis_name.clone(),
                    axis_origin_m: *origin,
                    axis_direction: geometry.axis_direction,
                    inner_radius_m: geometry.inner_radius_m,
                    outer_radius_m: geometry.outer_radius_m,
                    height_m: geometry.height_m,
                });
            }
        }
    }
    Ok(state)
}

pub fn inspect_document_revolve_creation(path: &str) -> Result<RevolveCreationState> {
    revolve_creation_state_with_kernel(
        &read_ocad(path)?,
        &opencad_kernel_occt::OcctGeometryKernel::new(),
    )
}

fn sweep_angle(doc: &OcadDocument, expr: &str) -> Result<f64> {
    let names = opencad_graph::parameter_names_in_expr(expr);
    let explicit = expr.split(|c: char| !c.is_alphabetic()).any(|u| {
        matches!(
            u,
            "deg" | "rad" | "degree" | "degrees" | "radian" | "radians"
        )
    });
    if names.is_empty() && !explicit {
        return Err(invalid(
            "angle needs explicit units or angle parameter names",
        ));
    }
    if names
        .iter()
        .any(|n| !opencad_graph::param_eval::is_angle_parameter(n))
    {
        return Err(invalid("angle parameter kind mismatch"));
    }
    let scope = opencad_graph::evaluate_param_graph_strict(&doc.parameters)?;
    opencad_graph::eval_angle_expr_strict(expr, &scope)
}

pub fn plan_revolve_create_with_kernel<K: GeometryKernel>(
    doc: &OcadDocument,
    create: &RevolveCreate,
    kernel: &K,
) -> Result<RevolveCreatePlan> {
    if create.document_id != doc.metadata.id.as_str()
        || create.revision != feature_tree(doc)?.revision
    {
        return Err(invalid("stale or foreign document"));
    }
    if create.name.trim().is_empty() {
        return Err(invalid("name is required"));
    }
    let state = revolve_creation_state_with_kernel(doc, kernel)?;
    let choice = state
        .choices
        .into_iter()
        .find(|c| {
            c.sketch_feature == create.sketch_feature
                && c.profile_ref == create.profile_ref
                && c.axis == create.axis
        })
        .ok_or_else(|| {
            invalid("choose a current rectangle and an axis beside it, before any body exists")
        })?;
    let angle_rad = sweep_angle(doc, &create.angle)?;
    let mut revolve = RevolveFeature::with_angle(
        &create.sketch_feature,
        &create.profile_ref,
        choice.axis_origin_m,
        choice.axis_direction,
        angle_rad,
        Some(create.angle.clone()),
    );
    if let RevolveAxis::Datum { feature_id } = &create.axis {
        revolve.axis_feature = Some(feature_id.clone());
    }
    let patch = DesignPatch::new(vec![PatchOperation::AddFeature {
        node: FeatureNode::new(
            &state.suggested_feature_id,
            &create.name,
            FeatureDefinition::Revolve(revolve),
        ),
        position: FeaturePosition::end(),
    }])
    .with_revision_precondition(&document_design_state(doc))?;
    opencad_ai::ensure_patch_valid(&opencad_file::dry_run_patch_document(doc, &patch))?;
    let mut candidate = doc.clone();
    apply_patch_to_document(&mut candidate, &patch)?;

    let model = regenerated(&candidate, kernel)?;
    let (geometry, displacement) = admitted_geometry(
        &model,
        &create.sketch_feature,
        &create.profile_ref,
        choice.axis_origin_m,
        choice.axis_direction,
        angle_rad,
    )?;
    let evidence = verify_editor_document(&candidate, kernel)?;
    // Compare the real kernel body with the exact annular-sector formulas. The
    // extra allowance is zero unless solved corners moved by `displacement`.
    let body = model
        .outputs
        .get(&state.suggested_feature_id)
        .and_then(|o| o.body.as_ref())
        .ok_or_else(|| invalid("missing physical output"))?;
    let expected = geometry.mass_properties(1.)?;
    let bounds_m = geometry.bounding_box();
    let diagonal = bounds_m
        .min
        .into_iter()
        .zip(bounds_m.max)
        .map(|(lo, hi)| (hi - lo).powi(2))
        .sum::<f64>()
        .sqrt();
    let volume_slack = 2. * expected.area_m2 * displacement;
    let centre_slack = volume_slack * diagonal / expected.volume_m3;
    let actual = kernel.mass_properties(body, 1.)?;
    if !actual.volume_m3.is_finite()
        || (actual.volume_m3 - expected.volume_m3).abs() > expected.volume_m3 * 1e-8 + volume_slack
    {
        return Err(invalid("physical volume disagrees"));
    }
    if actual
        .center_of_mass
        .into_iter()
        .zip(expected.center_of_mass)
        .any(|(a, b)| !a.is_finite() || (a - b).abs() > 1e-9 + centre_slack)
    {
        return Err(invalid("physical centre of mass disagrees"));
    }
    let actual = kernel.bounding_box(body)?;
    if actual
        .min
        .into_iter()
        .chain(actual.max)
        .zip(bounds_m.min.into_iter().chain(bounds_m.max))
        .any(|(a, b)| !a.is_finite() || (a - b).abs() > 3e-7)
    {
        return Err(invalid("physical bounds disagree"));
    }
    let mesh = kernel.tessellate(body, &opencad_geometry::TessellationSettings::default())?;
    opencad_feature::seated_standard_hole::validate_owned_hole_mesh(&mesh)?;
    Ok(RevolveCreatePlan {
        create: create.clone(),
        feature_id: state.suggested_feature_id,
        choice,
        angle_rad: geometry.sweep_rad,
        full_turn: geometry.full_turn,
        volume_m3: expected.volume_m3,
        bounds_m,
        patch,
        evidence,
    })
}

pub fn apply_revolve_create_with_kernel<K: GeometryKernel>(
    doc: &mut OcadDocument,
    create: &RevolveCreate,
    history: &mut DocumentHistory,
    kernel: &K,
) -> Result<FeatureEditResult> {
    let plan = plan_revolve_create_with_kernel(doc, create, kernel)?;
    let mut candidate = doc.clone();
    let mut next = history.clone();
    apply_patch_with_history(
        &mut candidate,
        &plan.patch,
        &mut next,
        "Create admitted revolve",
    )?;
    let result = FeatureEditResult {
        tree: feature_tree(&candidate)?,
        history: DocumentHistoryState::new(next.clone()),
        evidence: plan.evidence,
    };
    *doc = candidate;
    *history = next;
    Ok(result)
}

pub fn plan_document_revolve_create(
    path: &str,
    create: &RevolveCreate,
) -> Result<RevolveCreatePlan> {
    let doc = read_ocad(path)?;
    let mut plan = plan_revolve_create_with_kernel(
        &doc,
        create,
        &opencad_kernel_occt::OcctGeometryKernel::new(),
    )?;
    let mut candidate = doc;
    apply_patch_to_document(&mut candidate, &plan.patch)?;
    plan.evidence = verify_editor_document_native(&candidate)?;
    Ok(plan)
}

pub fn apply_document_revolve_create(
    path: &str,
    create: &RevolveCreate,
    history: Option<DocumentHistory>,
) -> Result<FeatureEditResult> {
    let mut doc = read_ocad(path)?;
    let result = apply_revolve_create_with_kernel(
        &mut doc,
        create,
        &mut history.unwrap_or_default(),
        &opencad_kernel_occt::OcctGeometryKernel::new(),
    )?;
    verify_editor_document_native(&doc)?;
    let current = read_ocad(path)?;
    if current.metadata.id.as_str() != create.document_id
        || feature_tree(&current)?.revision != create.revision
    {
        return Err(invalid("document changed during verification"));
    }
    write_ocad(path, &doc)?;
    Ok(result)
}
