//! ADR-117: backend-owned edge choices and verified constant-radius fillets.
use crate::editor::{
    feature_tree, verify_editor_document, verify_editor_document_native, EditorEvidence,
    FeatureEditResult,
};
use opencad_ai::{DesignPatch, FeaturePosition, PatchOperation};
use opencad_core::{Length, OpenCadError, Result, TopoRefId};
use opencad_feature::{FeatureDefinition, FeatureNode, FeatureRegistry, FilletFeature, PartModel};
use opencad_file::{
    apply_patch_to_document, apply_patch_with_history, document_design_state, read_ocad,
    write_ocad, DocumentHistory, DocumentHistoryState, OcadDocument,
};
use opencad_geometry::{
    BoundingBox, FilletEdgeSelector, GeometryKernel, KernelBody, MassProperties, TopoRef,
    TopoRefKind,
};
use serde::{Deserialize, Serialize};
use std::f64::consts::{FRAC_PI_2, FRAC_PI_4};

/// An edge or face must reach the outer side of the body within this distance.
const POSITION_TOLERANCE_M: f64 = 1e-9;
/// Relative to the removed volume: native perimeter mitres are about 3e-6 off the
/// exact value. The body term covers kernel integration.
const REMOVAL_TOLERANCE: f64 = 1e-5;
const BODY_TOLERANCE: f64 = 1e-10;

/// Outer side of the body, along a global axis.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum BodySide {
    #[serde(rename = "+x")]
    PlusX,
    #[serde(rename = "-x")]
    MinusX,
    #[serde(rename = "+y")]
    PlusY,
    #[serde(rename = "-y")]
    MinusY,
    #[serde(rename = "top")]
    Top,
    #[serde(rename = "bottom")]
    Bottom,
}

impl BodySide {
    const ALL: [Self; 6] = [
        Self::Top,
        Self::Bottom,
        Self::PlusX,
        Self::MinusX,
        Self::PlusY,
        Self::MinusY,
    ];
    const LATERAL: [Self; 4] = [Self::PlusX, Self::MinusX, Self::PlusY, Self::MinusY];

    /// Face role used by semantic references, and the global axis and sign.
    fn role(self) -> (&'static str, usize, f64) {
        match self {
            Self::PlusX => ("+x", 0, 1.),
            Self::MinusX => ("-x", 0, -1.),
            Self::PlusY => ("+y", 1, 1.),
            Self::MinusY => ("-y", 1, -1.),
            Self::Top => ("top", 2, 1.),
            Self::Bottom => ("bottom", 2, -1.),
        }
    }

    fn plane(self, bounds: &BoundingBox) -> f64 {
        let (_, axis, sign) = self.role();
        if sign > 0. {
            bounds.max[axis]
        } else {
            bounds.min[axis]
        }
    }
}

/// What to round. Kernel edge numbers and coordinates are never accepted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum FilletSelection {
    /// The straight edge where the top of the body meets one lateral side.
    TopEdge { side: BodySide },
    /// All four edges of one outer rectangular face.
    FacePerimeter { face: BodySide },
}

impl FilletSelection {
    fn kind_and_role(self) -> (TopoRefKind, String) {
        match self {
            Self::TopEdge { side } => (TopoRefKind::Edge, format!("top@{}", side.role().0)),
            Self::FacePerimeter { face } => (TopoRefKind::Face, face.role().0.into()),
        }
    }
}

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

fn invalid(message: &str) -> OpenCadError {
    OpenCadError::validation(format!("fillet creation: {message}"))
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

/// Exact material removed by a rolling ball of radius `r` along right-angled
/// convex edges, with its first moment.
struct Removal {
    volume_m3: f64,
    moment: [f64; 3],
}

/// Everything needed to predict one selection, in metres.
struct Edges {
    choice: FilletChoice,
    selector: FilletEdgeSelector,
    /// Face lengths for a perimeter; the edge length and zero for one edge.
    sides: [f64; 2],
    /// Unit directions into the body: one for a face, two for an edge.
    inward: Vec<[f64; 3]>,
}

impl Edges {
    fn removal(&self, r: f64) -> Removal {
        // Section between a corner and its quarter circle: area, and the first
        // moment about either face.
        let area = r * r * (1. - FRAC_PI_4);
        let first = r.powi(3) * (5. / 6. - FRAC_PI_4);
        let (volume_m3, depth_moment) = match self.choice.selection {
            FilletSelection::TopEdge { .. } => (area * self.sides[0], first * self.sides[0]),
            // Rounded edges meet in a mitre above each corner. Integrate the
            // shrinking rectangle through the depth of the ball.
            FilletSelection::FacePerimeter { .. } => {
                let length = 2. * (self.sides[0] + self.sides[1]);
                (
                    area * length - 4. * r.powi(3) * (5. / 3. - FRAC_PI_2),
                    first * length - 4. * r.powi(4) * (19. / 12. - FRAC_PI_2),
                )
            }
        };
        let moment = std::array::from_fn(|i| {
            volume_m3 * self.choice.center_m[i]
                + depth_moment * self.inward.iter().map(|d| d[i]).sum::<f64>()
        });
        Removal { volume_m3, moment }
    }

    /// Compare a real filleted body with the exact removal from its input.
    fn check<K: GeometryKernel>(
        &self,
        kernel: &K,
        before: &MassProperties,
        bounds: &BoundingBox,
        after: &KernelBody,
        radius_m: f64,
    ) -> Result<Removal> {
        let removal = self.removal(radius_m);
        let mass = kernel.mass_properties(after, 1.)?;
        let slack = removal.volume_m3 * REMOVAL_TOLERANCE + before.volume_m3 * BODY_TOLERANCE;
        let expected = before.volume_m3 - removal.volume_m3;
        if !mass.volume_m3.is_finite() || (mass.volume_m3 - expected).abs() > slack {
            return Err(invalid(
                "the radius reaches other geometry, or the edges do not meet at right angles",
            ));
        }
        let size = (0..3)
            .map(|i| bounds.max[i] - bounds.min[i])
            .fold(0., f64::max);
        for i in 0..3 {
            let moment = before.volume_m3 * before.center_of_mass[i] - removal.moment[i];
            if (mass.volume_m3 * mass.center_of_mass[i] - moment).abs() > slack * size * 4. {
                return Err(invalid("material was removed somewhere else"));
            }
        }
        Ok(removal)
    }
}

/// Outer bounds of the edge end points. Kernel boxes are padded by about 0.1 um,
/// which is too coarse to predict the removed material.
fn corner_bounds<K: GeometryKernel>(kernel: &K, body: &KernelBody) -> Option<BoundingBox> {
    // Edge numbers are 1-based and dense (ADR-018).
    let mut points = (1..)
        .map_while(|id| kernel.edge_endpoints(body, id).ok())
        .flatten();
    let first = points.next()?;
    let mut bounds = BoundingBox {
        min: first,
        max: first,
    };
    for point in points {
        for (i, value) in point.into_iter().enumerate() {
            bounds.min[i] = bounds.min[i].min(value);
            bounds.max[i] = bounds.max[i].max(value);
        }
    }
    Some(bounds)
}

/// Describe a selection from the outer bounds of `body`; `None` when the body
/// has no such edge. Whether the edges are plain is decided by a trial fillet.
fn edges<K: GeometryKernel>(
    kernel: &K,
    body: &KernelBody,
    bounds: &BoundingBox,
    faces: &[opencad_geometry::FaceRefDiscovery],
    top_edges: &[opencad_geometry::EdgeRefDiscovery],
    selection: FilletSelection,
) -> Option<Edges> {
    let extent = |i: usize| bounds.max[i] - bounds.min[i];
    let middle = |i: usize| (bounds.max[i] + bounds.min[i]) / 2.;
    let direction = |side: BodySide| {
        let (_, axis, sign) = side.role();
        let mut inward = [0.; 3];
        inward[axis] = -sign;
        inward
    };
    let (_, role) = selection.kind_and_role();
    let (sides, center_m, radius_limit_m, inward, selector) = match selection {
        FilletSelection::TopEdge { side } => {
            let (_, axis, _) = side.role();
            if axis == 2 {
                return None;
            }
            let along = 1 - axis;
            // Regeneration picks the longest edge with this role, so a tie or a
            // longer inner edge must not be offered.
            let mut matching: Vec<_> = top_edges.iter().filter(|e| e.role == role).collect();
            matching.sort_by(|a, b| b.length_m.total_cmp(&a.length_m));
            let edge = matching.first()?;
            if matching
                .get(1)
                .is_some_and(|next| edge.length_m - next.length_m <= edge.length_m * 1e-5)
            {
                return None;
            }
            let ends = kernel
                .straight_edge_endpoints(body, edge.kernel_edge_id)
                .ok()?;
            let outer = side.plane(bounds);
            let top = BodySide::Top.plane(bounds);
            if ends.iter().any(|p| {
                (p[axis] - outer).abs() > POSITION_TOLERANCE_M
                    || (p[2] - top).abs() > POSITION_TOLERANCE_M
            }) {
                return None;
            }
            (
                [(ends[1][along] - ends[0][along]).abs(), 0.],
                std::array::from_fn(|i| (ends[0][i] + ends[1][i]) / 2.),
                extent(axis).min(extent(2)),
                vec![direction(side), direction(BodySide::Top)],
                FilletEdgeSelector::EdgeRole { role },
            )
        }
        FilletSelection::FacePerimeter { face } => {
            let (_, axis, _) = face.role();
            let mut ids: Vec<u64> = faces
                .iter()
                .filter(|f| f.role == role)
                .map(|f| f.kernel_face_id)
                .collect();
            ids.sort_unstable();
            ids.dedup();
            let [kernel_face_id] = ids[..] else {
                return None;
            };
            let across = [(axis + 1) % 3, (axis + 2) % 3];
            let sides = across.map(extent);
            let mut center: [f64; 3] = std::array::from_fn(middle);
            center[axis] = face.plane(bounds);
            (
                sides,
                center,
                extent(axis).min(sides[0] / 2.).min(sides[1] / 2.),
                vec![direction(face)],
                FilletEdgeSelector::FacePerimeter { kernel_face_id },
            )
        }
    };
    let length_m = match selection {
        FilletSelection::TopEdge { .. } => sides[0],
        FilletSelection::FacePerimeter { .. } => 2. * (sides[0] + sides[1]),
    };
    (length_m > POSITION_TOLERANCE_M && radius_limit_m > POSITION_TOLERANCE_M).then_some(Edges {
        choice: FilletChoice {
            selection,
            target_feature: String::new(),
            target_name: String::new(),
            length_m,
            center_m,
            radius_limit_m,
        },
        selector,
        sides,
        inward,
    })
}

/// Feature that owns the current body, and that body.
fn current_body(doc: &OcadDocument, model: &PartModel) -> Option<(String, KernelBody)> {
    doc.feature_graph
        .ordered_ids()
        .iter()
        .rev()
        .find_map(|id| Some((id.clone(), model.outputs.get(id)?.body.clone()?)))
}

fn admitted<K: GeometryKernel>(
    model: &PartModel,
    target: &str,
    body: &KernelBody,
    kernel: &K,
    wanted: &[FilletSelection],
) -> Result<Vec<Edges>> {
    let nodes: Vec<FeatureNode> = model.nodes.values().cloned().collect();
    let faces = opencad_feature::face_discover::discover_face_refs_from_body(kernel, body, &nodes)?;
    let top_edges = kernel.discover_body_edges(body)?;
    let Some(bounds) = corner_bounds(kernel, body) else {
        return Ok(Vec::new());
    };
    let before = kernel.mass_properties(body, 1.)?;
    let mut found = Vec::new();
    for selection in wanted {
        let Some(mut item) = edges(kernel, body, &bounds, &faces, &top_edges, *selection) else {
            continue;
        };
        // A small trial shows whether these are plain right-angled edges that
        // this kernel can round. Its result is discarded.
        let trial = item.choice.radius_limit_m / 100.;
        let plain = kernel
            .fillet_edges(body.clone(), trial, item.selector.clone())
            .and_then(|after| item.check(kernel, &before, &bounds, &after, trial));
        if plain.is_err() {
            continue;
        }
        item.choice.target_feature = target.into();
        item.choice.target_name = model.nodes[target].name.clone();
        found.push(item);
    }
    Ok(found)
}

fn every_selection() -> Vec<FilletSelection> {
    BodySide::LATERAL
        .into_iter()
        .map(|side| FilletSelection::TopEdge { side })
        .chain(
            BodySide::ALL
                .into_iter()
                .map(|face| FilletSelection::FacePerimeter { face }),
        )
        .collect()
}

fn empty_state(doc: &OcadDocument) -> Result<FilletCreationState> {
    let n = (1..=doc.feature_nodes.len().saturating_add(1))
        .find(|n| {
            !doc.feature_nodes
                .iter()
                .any(|f| f.id == format!("feature:fillet_{n}"))
        })
        .ok_or_else(|| invalid("no free feature identity"))?;
    Ok(FilletCreationState {
        document_id: doc.metadata.id.as_str().into(),
        revision: feature_tree(doc)?.revision,
        suggested_feature_id: format!("feature:fillet_{n}"),
        choices: Vec::new(),
    })
}

pub fn fillet_creation_state_with_kernel<K: GeometryKernel>(
    doc: &OcadDocument,
    kernel: &K,
) -> Result<FilletCreationState> {
    let mut state = empty_state(doc)?;
    let model = regenerated(doc, kernel)?;
    if let Some((target, body)) = current_body(doc, &model) {
        state.choices = admitted(&model, &target, &body, kernel, &every_selection())?
            .into_iter()
            .map(|item| item.choice)
            .collect();
    }
    Ok(state)
}

pub fn inspect_document_fillet_creation(path: &str) -> Result<FilletCreationState> {
    fillet_creation_state_with_kernel(
        &read_ocad(path)?,
        &opencad_kernel_occt::OcctGeometryKernel::new(),
    )
}

fn radius(doc: &OcadDocument, expr: &str) -> Result<f64> {
    let names = opencad_graph::parameter_names_in_expr(expr);
    let explicit = expr
        .split(|c: char| !c.is_alphabetic())
        .any(|unit| matches!(unit, "m" | "mm" | "cm" | "in"));
    if names.is_empty() && !explicit {
        return Err(invalid("radius needs explicit units or a length parameter"));
    }
    if names
        .iter()
        .any(|n| opencad_graph::param_eval::is_angle_parameter(n))
    {
        return Err(invalid("radius needs a length, not an angle"));
    }
    let scope = opencad_graph::evaluate_param_graph_strict(&doc.parameters)?;
    let value = opencad_graph::eval_length_expr_strict(expr, &scope)?;
    if !value.is_finite() || value <= POSITION_TOLERANCE_M {
        return Err(invalid("radius must be positive"));
    }
    Ok(value)
}

/// Reuse a plain role reference, or name a new one after the target feature.
fn reference(
    doc: &OcadDocument,
    selection: FilletSelection,
    target: &str,
) -> Result<(TopoRef, bool)> {
    let (kind, role) = selection.kind_and_role();
    if let Some(existing) = doc.semantic_refs.iter().find(|r| {
        r.kind == kind
            && r.semantic.role.as_deref() == Some(role.as_str())
            && r.semantic.created_by == target
            && r.geometric_fingerprint.is_none()
            && r.fallback_query.is_none()
    }) {
        return Ok((existing.clone(), false));
    }
    let owner = target.strip_prefix("feature:").unwrap_or(target);
    let slug = role
        .replace("top@", "top_")
        .replace('+', "plus_")
        .replace('-', "minus_");
    let (group, build): (_, fn(TopoRefId, String, String) -> TopoRef) = match kind {
        TopoRefKind::Edge => ("edge", |id, by, role| TopoRef::edge(id, by, role)),
        _ => ("face", |id, by, role| TopoRef::face(id, by, role)),
    };
    let base = format!("ref:{group}:{owner}_{slug}");
    let id = std::iter::once(base.clone())
        .chain((2..=doc.semantic_refs.len() + 2).map(|n| format!("{base}_{n}")))
        .find(|id| !doc.semantic_refs.iter().any(|r| r.ref_id.as_str() == id))
        .ok_or_else(|| invalid("no free reference identity"))?;
    Ok((build(TopoRefId::new(id)?, target.into(), role), true))
}

pub fn plan_fillet_create_with_kernel<K: GeometryKernel>(
    doc: &OcadDocument,
    create: &FilletCreate,
    kernel: &K,
) -> Result<FilletCreatePlan> {
    let state = empty_state(doc)?;
    if create.document_id != state.document_id || create.revision != state.revision {
        return Err(invalid("stale or foreign document"));
    }
    if create.name.trim().is_empty() {
        return Err(invalid("name is required"));
    }
    let radius_m = radius(doc, &create.radius)?;
    let model = regenerated(doc, kernel)?;
    let selected = current_body(doc, &model)
        .map(|(target, body)| {
            admitted(&model, &target, &body, kernel, &[create.selection])
                .map(|found| found.into_iter().next())
        })
        .transpose()?
        .flatten()
        .ok_or_else(|| invalid("choose a current edge or face from the list"))?;
    let choice = selected.choice.clone();
    if radius_m >= choice.radius_limit_m {
        return Err(invalid(&format!(
            "radius must be smaller than {} mm here",
            choice.radius_limit_m * 1000.
        )));
    }
    let (reference, adds_reference) = reference(doc, create.selection, &choice.target_feature)?;
    let length = Length::from_meters(radius_m);
    let expr = Some(create.radius.clone());
    let definition = match create.selection {
        FilletSelection::TopEdge { .. } => FilletFeature::on_edge_ref(
            &choice.target_feature,
            reference.ref_id.as_str(),
            length,
            expr,
        ),
        FilletSelection::FacePerimeter { .. } => FilletFeature::on_face_ref(
            &choice.target_feature,
            reference.ref_id.as_str(),
            length,
            expr,
        ),
    };
    let reference_id = reference.ref_id.as_str().to_string();
    let mut operations = Vec::new();
    if adds_reference {
        operations.push(PatchOperation::AddSemanticRef {
            topo_ref: Box::new(reference),
        });
    }
    operations.push(PatchOperation::AddFeature {
        node: FeatureNode::new(
            &state.suggested_feature_id,
            &create.name,
            FeatureDefinition::Fillet(definition),
        ),
        position: FeaturePosition::end(),
    });
    let patch =
        DesignPatch::new(operations).with_revision_precondition(&document_design_state(doc))?;
    opencad_ai::ensure_patch_valid(&opencad_file::dry_run_patch_document(doc, &patch))?;
    let mut candidate = doc.clone();
    apply_patch_to_document(&mut candidate, &patch)?;
    let evidence = verify_editor_document(&candidate, kernel)?;

    // Measure the authored feature, not the trial: its reference must have
    // selected the reviewed edges.
    let after = regenerated(&candidate, kernel)?;
    let body = |id: &str| {
        after
            .outputs
            .get(id)
            .and_then(|o| o.body.clone())
            .ok_or_else(|| invalid("missing physical body"))
    };
    let (input, output) = (
        body(&choice.target_feature)?,
        body(&state.suggested_feature_id)?,
    );
    let bounds = kernel.bounding_box(&input)?;
    let before = kernel.mass_properties(&input, 1.)?;
    let removal = selected.check(kernel, &before, &bounds, &output, radius_m)?;
    let rounded = kernel.bounding_box(&output)?;
    if (0..3).any(|i| {
        (bounds.min[i] - rounded.min[i]).abs() > 3e-7
            || (bounds.max[i] - rounded.max[i]).abs() > 3e-7
    }) {
        return Err(invalid("rounding changed the outer size"));
    }
    let mesh = kernel.tessellate(&output, &opencad_geometry::TessellationSettings::default())?;
    opencad_feature::seated_standard_hole::validate_owned_hole_mesh(&mesh)?;
    Ok(FilletCreatePlan {
        create: create.clone(),
        feature_id: state.suggested_feature_id,
        choice,
        reference_id,
        adds_reference,
        radius_m,
        removed_volume_m3: removal.volume_m3,
        volume_m3: before.volume_m3 - removal.volume_m3,
        patch,
        evidence,
    })
}

pub fn apply_fillet_create_with_kernel<K: GeometryKernel>(
    doc: &mut OcadDocument,
    create: &FilletCreate,
    history: &mut DocumentHistory,
    kernel: &K,
) -> Result<FeatureEditResult> {
    let plan = plan_fillet_create_with_kernel(doc, create, kernel)?;
    let mut candidate = doc.clone();
    let mut next = history.clone();
    apply_patch_with_history(
        &mut candidate,
        &plan.patch,
        &mut next,
        "Create admitted fillet",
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

pub fn plan_document_fillet_create(path: &str, create: &FilletCreate) -> Result<FilletCreatePlan> {
    let doc = read_ocad(path)?;
    let mut plan = plan_fillet_create_with_kernel(
        &doc,
        create,
        &opencad_kernel_occt::OcctGeometryKernel::new(),
    )?;
    let mut candidate = doc;
    apply_patch_to_document(&mut candidate, &plan.patch)?;
    plan.evidence = verify_editor_document_native(&candidate)?;
    Ok(plan)
}

pub fn apply_document_fillet_create(
    path: &str,
    create: &FilletCreate,
    history: Option<DocumentHistory>,
) -> Result<FeatureEditResult> {
    let mut doc = read_ocad(path)?;
    let result = apply_fillet_create_with_kernel(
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
