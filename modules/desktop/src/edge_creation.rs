//! ADR-117/ADR-118: backend-owned edge choices and verified fillets and chamfers.
//!
//! `fillet_creation` and `chamfer_creation` are the public entry points.
//! `shell_creation` shares its body sides, references and publication.
use crate::editor::{
    feature_tree, verified, verify_editor_document_native, EditorEvidence, FeatureEditResult,
};
use opencad_ai::{DesignPatch, FeaturePosition, PatchOperation};
use opencad_core::{Length, OpenCadError, Result, TopoRefId};
use opencad_feature::{
    ChamferFeature, FeatureDefinition, FeatureNode, FeatureRegistry, FilletFeature, PartModel,
};
use opencad_file::{
    apply_patch_to_document, apply_patch_with_history, document_design_state, read_ocad,
    write_ocad, DocumentHistory, DocumentHistoryState, OcadDocument,
};
use opencad_geometry::{
    BoundingBox, FilletEdgeSelector, GeometryKernel, KernelBody, MassProperties, TopoRef,
    TopoRefKind,
};
use serde::{Deserialize, Serialize};
use std::cell::OnceCell;
use std::f64::consts::{FRAC_PI_2, FRAC_PI_4};

/// An edge or face must reach the outer side of the body within this distance.
pub(crate) const POSITION_TOLERANCE_M: f64 = 1e-9;
/// Largest distance at which a split of a flat face counts as touching an edge.
/// Same as the kernel's plane tolerance, so a doubtful edge is not tried.
const SPLIT_TOLERANCE_M: f64 = 1e-6;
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
    pub(crate) const ALL: [Self; 6] = [
        Self::Top,
        Self::Bottom,
        Self::PlusX,
        Self::MinusX,
        Self::PlusY,
        Self::MinusY,
    ];
    const LATERAL: [Self; 4] = [Self::PlusX, Self::MinusX, Self::PlusY, Self::MinusY];

    /// Face role used by semantic references, and the global axis and sign.
    pub(crate) fn role(self) -> (&'static str, usize, f64) {
        match self {
            Self::PlusX => ("+x", 0, 1.),
            Self::MinusX => ("-x", 0, -1.),
            Self::PlusY => ("+y", 1, 1.),
            Self::MinusY => ("-y", 1, -1.),
            Self::Top => ("top", 2, 1.),
            Self::Bottom => ("bottom", 2, -1.),
        }
    }

    pub(crate) fn plane(self, bounds: &BoundingBox) -> f64 {
        let (_, axis, sign) = self.role();
        if sign > 0. {
            bounds.max[axis]
        } else {
            bounds.min[axis]
        }
    }
}

/// Corner where two lateral outer sides of the body meet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum BodyCorner {
    #[serde(rename = "+x+y")]
    PlusXPlusY,
    #[serde(rename = "-x+y")]
    MinusXPlusY,
    #[serde(rename = "+x-y")]
    PlusXMinusY,
    #[serde(rename = "-x-y")]
    MinusXMinusY,
}

impl BodyCorner {
    pub(crate) const ALL: [Self; 4] = [
        Self::PlusXPlusY,
        Self::MinusXPlusY,
        Self::PlusXMinusY,
        Self::MinusXMinusY,
    ];

    pub(crate) fn sides(self) -> [BodySide; 2] {
        match self {
            Self::PlusXPlusY => [BodySide::PlusX, BodySide::PlusY],
            Self::MinusXPlusY => [BodySide::MinusX, BodySide::PlusY],
            Self::PlusXMinusY => [BodySide::PlusX, BodySide::MinusY],
            Self::MinusXMinusY => [BodySide::MinusX, BodySide::MinusY],
        }
    }
}

/// Which edges to cut. Kernel edge numbers and coordinates are never accepted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum EdgeSelection {
    /// The straight edge where the top of the body meets one lateral side.
    TopEdge { side: BodySide },
    /// The straight vertical edge at one outer corner.
    VerticalEdge { corner: BodyCorner },
    /// All four edges of one outer rectangular face.
    FacePerimeter { face: BodySide },
}

impl EdgeSelection {
    fn kind_and_role(self) -> (TopoRefKind, String) {
        match self {
            Self::TopEdge { side } => (TopoRefKind::Edge, format!("top@{}", side.role().0)),
            Self::VerticalEdge { corner } => {
                let [x, y] = corner.sides().map(|side| side.role().0);
                (TopoRefKind::Edge, format!("{x}@{y}"))
            }
            Self::FacePerimeter { face } => (TopoRefKind::Face, face.role().0.into()),
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct EdgeChoice {
    pub selection: EdgeSelection,
    pub target_feature: String,
    pub target_name: String,
    pub length_m: f64,
    pub center_m: [f64; 3],
    pub limit_m: f64,
}

pub(crate) struct EdgeState {
    pub document_id: String,
    pub revision: String,
    pub suggested_feature_id: String,
    pub choices: Vec<EdgeChoice>,
}

pub(crate) struct EdgeCreate<'a> {
    pub document_id: &'a str,
    pub revision: &'a str,
    pub selection: EdgeSelection,
    /// Radius or distance expression.
    pub size: &'a str,
    pub name: &'a str,
}

pub(crate) struct EdgePlan {
    pub feature_id: String,
    pub choice: EdgeChoice,
    pub reference_id: String,
    pub adds_reference: bool,
    pub size_m: f64,
    pub removed_volume_m3: f64,
    pub volume_m3: f64,
    pub patch: DesignPatch,
    pub evidence: EditorEvidence,
}

/// How a right-angled convex edge is cut.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EdgeCut {
    /// Constant-radius fillet.
    Round,
    /// Chamfer with equal distances on both faces.
    Bevel,
}

impl EdgeCut {
    /// Feature type and the name of its size.
    fn names(self) -> (&'static str, &'static str) {
        match self {
            Self::Round => ("fillet", "radius"),
            Self::Bevel => ("chamfer", "distance"),
        }
    }

    fn invalid(self, message: &str) -> OpenCadError {
        OpenCadError::validation(format!("{} creation: {message}", self.names().0))
    }

    fn apply<K: GeometryKernel>(
        self,
        kernel: &K,
        body: KernelBody,
        size_m: f64,
        selector: FilletEdgeSelector,
    ) -> Result<KernelBody> {
        match self {
            Self::Round => kernel.fillet_edges(body, size_m, selector),
            Self::Bevel => kernel.chamfer_edges(body, size_m, selector),
        }
    }

    fn definition(
        self,
        kind: TopoRefKind,
        target: &str,
        reference: &str,
        size: Length,
        expr: Option<String>,
    ) -> FeatureDefinition {
        match (self, kind) {
            (Self::Round, TopoRefKind::Edge) => {
                FeatureDefinition::Fillet(FilletFeature::on_edge_ref(target, reference, size, expr))
            }
            (Self::Round, _) => {
                FeatureDefinition::Fillet(FilletFeature::on_face_ref(target, reference, size, expr))
            }
            (Self::Bevel, TopoRefKind::Edge) => FeatureDefinition::Chamfer(
                ChamferFeature::on_edge_ref(target, reference, size, expr),
            ),
            (Self::Bevel, _) => FeatureDefinition::Chamfer(ChamferFeature::on_face_ref(
                target, reference, size, expr,
            )),
        }
    }

    /// Area removed from a square corner, and its first moment about either face.
    fn section(self, size: f64) -> (f64, f64) {
        match self {
            Self::Round => (
                size.powi(2) * (1. - FRAC_PI_4),
                size.powi(3) * (5. / 6. - FRAC_PI_4),
            ),
            Self::Bevel => (size.powi(2) / 2., size.powi(3) / 6.),
        }
    }

    /// Volume counted twice where the four cuts of a rectangle meet, and its
    /// first moment about the rectangle.
    fn mitres(self, size: f64) -> (f64, f64) {
        match self {
            Self::Round => (
                4. * size.powi(3) * (5. / 3. - FRAC_PI_2),
                4. * size.powi(4) * (19. / 12. - FRAC_PI_2),
            ),
            Self::Bevel => (4. * size.powi(3) / 3., size.powi(4) / 3.),
        }
    }
}

pub(crate) fn regenerated<K: GeometryKernel>(doc: &OcadDocument, kernel: &K) -> Result<PartModel> {
    let mut model = doc.clone().into_part_model();
    model.regenerate(
        kernel,
        &FeatureRegistry::with_defaults(),
        Some(&doc.parameters),
        Some(&doc.semantic_refs),
    )?;
    Ok(model)
}

/// A document whose part is built when something first asks for it, and then
/// shared by everything that reads the same document in one request.
pub(crate) struct SharedPart<'a, K: GeometryKernel> {
    pub doc: &'a OcadDocument,
    pub kernel: &'a K,
    built: OnceCell<std::result::Result<PartModel, String>>,
}

impl<'a, K: GeometryKernel> SharedPart<'a, K> {
    pub fn new(doc: &'a OcadDocument, kernel: &'a K) -> Self {
        Self {
            doc,
            kernel,
            built: OnceCell::new(),
        }
    }

    pub fn model(&self) -> Result<&PartModel> {
        let mut failure = None;
        let built = self.built.get_or_init(|| {
            regenerated(self.doc, self.kernel).map_err(|error| {
                let text = error.to_string();
                failure = Some(error);
                text
            })
        });
        built
            .as_ref()
            .map_err(|text| failure.unwrap_or_else(|| OpenCadError::Other(text.clone())))
    }
}

/// Exact material removed along right-angled convex edges, with its first
/// moment.
struct Removal {
    volume_m3: f64,
    moment: [f64; 3],
}

/// Everything needed to predict one selection, in metres.
struct Edges {
    cut: EdgeCut,
    choice: EdgeChoice,
    selector: FilletEdgeSelector,
    /// Face lengths for a perimeter; the edge length and zero for one edge.
    sides: [f64; 2],
    /// Unit directions into the body: one for a face, two for an edge.
    inward: Vec<[f64; 3]>,
}

impl Edges {
    fn removal(&self, size: f64) -> Removal {
        let (area, first) = self.cut.section(size);
        let (volume_m3, depth_moment) = match self.choice.selection {
            EdgeSelection::TopEdge { .. } | EdgeSelection::VerticalEdge { .. } => {
                (area * self.sides[0], first * self.sides[0])
            }
            // Integrating the shrinking rectangle through the depth of the cut
            // gives the edge sections less the overlaps at the four corners.
            EdgeSelection::FacePerimeter { .. } => {
                let length = 2. * (self.sides[0] + self.sides[1]);
                let (volume, moment) = self.cut.mitres(size);
                (area * length - volume, first * length - moment)
            }
        };
        let moment = std::array::from_fn(|i| {
            volume_m3 * self.choice.center_m[i]
                + depth_moment * self.inward.iter().map(|d| d[i]).sum::<f64>()
        });
        Removal { volume_m3, moment }
    }

    /// Whether `point` lies on a selected edge or its ends. For a perimeter, any
    /// point in the plane of the face counts.
    fn touches(&self, point: [f64; 3]) -> bool {
        let offset: [f64; 3] = std::array::from_fn(|i| point[i] - self.choice.center_m[i]);
        let along = |d: &[f64; 3]| (0..3).map(|i| offset[i] * d[i]).sum::<f64>().abs();
        let across = self.inward.iter().all(|d| along(d) <= SPLIT_TOLERANCE_M);
        let distance = offset.iter().map(|v| v * v).sum::<f64>().sqrt();
        match self.choice.selection {
            EdgeSelection::FacePerimeter { .. } => across,
            _ => across && distance <= self.sides[0] / 2. + SPLIT_TOLERANCE_M,
        }
    }

    /// Compare a real cut body with the exact removal from its input.
    fn check<K: GeometryKernel>(
        &self,
        kernel: &K,
        before: &MassProperties,
        bounds: &BoundingBox,
        after: &KernelBody,
        size_m: f64,
    ) -> Result<Removal> {
        let removal = self.removal(size_m);
        let mass = kernel.mass_properties(after, 1.)?;
        let slack = removal.volume_m3 * REMOVAL_TOLERANCE + before.volume_m3 * BODY_TOLERANCE;
        let expected = before.volume_m3 - removal.volume_m3;
        if !mass.volume_m3.is_finite() || (mass.volume_m3 - expected).abs() > slack {
            return Err(self.cut.invalid(&format!(
                "the {} reaches other geometry, or the edges do not meet at right angles",
                self.cut.names().1
            )));
        }
        let size = (0..3)
            .map(|i| bounds.max[i] - bounds.min[i])
            .fold(0., f64::max);
        for i in 0..3 {
            let moment = before.volume_m3 * before.center_of_mass[i] - removal.moment[i];
            if (mass.volume_m3 * mass.center_of_mass[i] - moment).abs() > slack * size * 4. {
                return Err(self.cut.invalid("material was removed somewhere else"));
            }
        }
        Ok(removal)
    }
}

/// Outer bounds of the edge end points. Kernel boxes are padded by about 0.1 um,
/// which is too coarse to predict the removed material.
pub(crate) fn corner_bounds<K: GeometryKernel>(
    kernel: &K,
    body: &KernelBody,
) -> Option<BoundingBox> {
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
/// has no such edge. Whether the edges are plain is decided by a trial cut.
fn edges<K: GeometryKernel>(
    cut: EdgeCut,
    kernel: &K,
    body: &KernelBody,
    bounds: &BoundingBox,
    faces: &[opencad_geometry::FaceRefDiscovery],
    edge_roles: &[opencad_geometry::EdgeRefDiscovery],
    selection: EdgeSelection,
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
    let (sides, center_m, limit_m, inward, selector) = match selection {
        EdgeSelection::TopEdge { side } => {
            let (_, axis, _) = side.role();
            if axis == 2 {
                return None;
            }
            let along = 1 - axis;
            // Regeneration picks the longest edge with this role, so a tie or a
            // longer inner edge must not be offered.
            let mut matching: Vec<_> = edge_roles.iter().filter(|e| e.role == role).collect();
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
        EdgeSelection::VerticalEdge { corner } => {
            let mut matching = edge_roles.iter().filter(|e| e.role == role);
            let (Some(edge), None) = (matching.next(), matching.next()) else {
                return None;
            };
            let ends = kernel
                .straight_edge_endpoints(body, edge.kernel_edge_id)
                .ok()?;
            let sides = corner.sides();
            if ends.iter().any(|p| {
                sides.iter().any(|side| {
                    (p[side.role().1] - side.plane(bounds)).abs() > POSITION_TOLERANCE_M
                })
            }) {
                return None;
            }
            (
                [(ends[1][2] - ends[0][2]).abs(), 0.],
                std::array::from_fn(|i| (ends[0][i] + ends[1][i]) / 2.),
                extent(0).min(extent(1)),
                sides.map(direction).to_vec(),
                FilletEdgeSelector::EdgeRole { role },
            )
        }
        EdgeSelection::FacePerimeter { face } => {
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
        EdgeSelection::TopEdge { .. } | EdgeSelection::VerticalEdge { .. } => sides[0],
        EdgeSelection::FacePerimeter { .. } => 2. * (sides[0] + sides[1]),
    };
    (length_m > POSITION_TOLERANCE_M && limit_m > POSITION_TOLERANCE_M).then_some(Edges {
        cut,
        choice: EdgeChoice {
            selection,
            target_feature: String::new(),
            target_name: String::new(),
            length_m,
            center_m,
            limit_m,
        },
        selector,
        sides,
        inward,
    })
}

/// Feature that owns the current body, and that body.
pub(crate) fn current_body(doc: &OcadDocument, model: &PartModel) -> Option<(String, KernelBody)> {
    doc.feature_graph
        .ordered_ids()
        .iter()
        .rev()
        .find_map(|id| Some((id.clone(), model.outputs.get(id)?.body.clone()?)))
}

/// End points of the edges that split a flat face of `body`.
fn split_ends<K: GeometryKernel>(kernel: &K, body: &KernelBody) -> Result<Vec<[f64; 3]>> {
    let mut points = Vec::new();
    for id in kernel.flat_face_splits(body)? {
        points.extend(kernel.edge_endpoints(body, id)?);
    }
    Ok(points)
}

fn admitted<K: GeometryKernel>(
    cut: EdgeCut,
    model: &PartModel,
    target: &str,
    body: &KernelBody,
    kernel: &K,
    wanted: &[EdgeSelection],
) -> Result<Vec<Edges>> {
    let nodes: Vec<FeatureNode> = model.nodes.values().cloned().collect();
    let faces = opencad_feature::face_discover::discover_face_refs_from_body(kernel, body, &nodes)?;
    let edge_roles = kernel.discover_body_edges(body)?;
    let Some(bounds) = corner_bounds(kernel, body) else {
        return Ok(Vec::new());
    };
    let before = kernel.mass_properties(body, 1.)?;
    // ADR-151: next to a split flat face the kernel fails to cut a chamfer, or
    // never finishes, depending on the size. Such edges must not be tried.
    let splits = match cut {
        EdgeCut::Bevel => split_ends(kernel, body)?,
        EdgeCut::Round => Vec::new(),
    };
    let mut found = Vec::new();
    for selection in wanted {
        let Some(mut item) = edges(cut, kernel, body, &bounds, &faces, &edge_roles, *selection)
        else {
            continue;
        };
        if splits.iter().any(|point| item.touches(*point)) {
            continue;
        }
        // A small trial shows whether these are plain right-angled edges that
        // this kernel can cut. Its result is discarded.
        let trial = item.choice.limit_m / 100.;
        let plain = cut
            .apply(kernel, body.clone(), trial, item.selector.clone())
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

fn every_selection() -> Vec<EdgeSelection> {
    BodySide::LATERAL
        .into_iter()
        .map(|side| EdgeSelection::TopEdge { side })
        .chain(
            BodyCorner::ALL
                .into_iter()
                .map(|corner| EdgeSelection::VerticalEdge { corner }),
        )
        .chain(
            BodySide::ALL
                .into_iter()
                .map(|face| EdgeSelection::FacePerimeter { face }),
        )
        .collect()
}

/// First unused `feature:<kind>_<n>`.
pub(crate) fn free_feature_id(doc: &OcadDocument, kind: &str) -> Result<String> {
    (1..=doc.feature_nodes.len().saturating_add(1))
        .map(|n| format!("feature:{kind}_{n}"))
        .find(|id| !doc.feature_nodes.iter().any(|f| &f.id == id))
        .ok_or_else(|| OpenCadError::validation("no free feature identity"))
}

fn empty_state(cut: EdgeCut, doc: &OcadDocument) -> Result<EdgeState> {
    let suggested_feature_id = free_feature_id(doc, cut.names().0)?;
    Ok(EdgeState {
        document_id: doc.metadata.id.as_str().into(),
        revision: feature_tree(doc)?.revision,
        suggested_feature_id,
        choices: Vec::new(),
    })
}

pub(crate) fn state<K: GeometryKernel>(cut: EdgeCut, part: &SharedPart<K>) -> Result<EdgeState> {
    let (doc, kernel) = (part.doc, part.kernel);
    let mut state = empty_state(cut, doc)?;
    let model = part.model()?;
    if let Some((target, body)) = current_body(doc, model) {
        state.choices = admitted(cut, model, &target, &body, kernel, &every_selection())?
            .into_iter()
            .map(|item| item.choice)
            .collect();
    }
    Ok(state)
}

/// Evaluate a length with explicit units or length parameters. It may be negative.
pub(crate) fn signed_length(
    doc: &OcadDocument,
    expr: &str,
    refuse: impl Fn(&str) -> OpenCadError,
) -> Result<f64> {
    let names = opencad_graph::parameter_names_in_expr(expr);
    let explicit = expr
        .split(|c: char| !c.is_alphabetic())
        .any(|unit| matches!(unit, "m" | "mm" | "cm" | "in"));
    if names.is_empty() && !explicit {
        return Err(refuse("needs explicit units or a length parameter"));
    }
    if names
        .iter()
        .any(|n| opencad_graph::param_eval::is_angle_parameter(n))
    {
        return Err(refuse("needs a length, not an angle"));
    }
    let scope = opencad_graph::evaluate_param_graph_strict(&doc.parameters)?;
    let value = opencad_graph::eval_length_expr_strict(expr, &scope)?;
    if !value.is_finite() {
        return Err(refuse("must be finite"));
    }
    Ok(value)
}

/// As [`signed_length`], but refuse zero and negative values.
pub(crate) fn positive_length(
    doc: &OcadDocument,
    expr: &str,
    refuse: impl Fn(&str) -> OpenCadError,
) -> Result<f64> {
    let value = signed_length(doc, expr, &refuse)?;
    if value <= POSITION_TOLERANCE_M {
        return Err(refuse("must be positive"));
    }
    Ok(value)
}

/// Reuse a plain role reference, or name a new one after the target feature.
pub(crate) fn reference(
    doc: &OcadDocument,
    kind: TopoRefKind,
    role: &str,
    target: &str,
) -> Result<(TopoRef, bool)> {
    if let Some(existing) = doc.semantic_refs.iter().find(|r| {
        r.kind == kind
            && r.semantic.role.as_deref() == Some(role)
            && r.semantic.created_by == target
            && r.geometric_fingerprint.is_none()
            && r.fallback_query.is_none()
    }) {
        return Ok((existing.clone(), false));
    }
    let owner = target.strip_prefix("feature:").unwrap_or(target);
    let slug = role
        .replace("top@", "top_")
        .replace('@', "_")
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
        .ok_or_else(|| OpenCadError::validation("no free reference identity"))?;
    Ok((build(TopoRefId::new(id)?, target.into(), role.into()), true))
}

pub(crate) fn plan<K: GeometryKernel>(
    cut: EdgeCut,
    doc: &OcadDocument,
    create: &EdgeCreate,
    kernel: &K,
) -> Result<EdgePlan> {
    let state = empty_state(cut, doc)?;
    if create.document_id != state.document_id || create.revision != state.revision {
        return Err(cut.invalid("stale or foreign document"));
    }
    if create.name.trim().is_empty() {
        return Err(cut.invalid("name is required"));
    }
    let size_m = positive_length(doc, create.size, |problem| {
        cut.invalid(&format!("{} {problem}", cut.names().1))
    })?;
    let model = regenerated(doc, kernel)?;
    let selected = current_body(doc, &model)
        .map(|(target, body)| {
            admitted(cut, &model, &target, &body, kernel, &[create.selection])
                .map(|found| found.into_iter().next())
        })
        .transpose()?
        .flatten()
        .ok_or_else(|| cut.invalid("choose a current edge or face from the list"))?;
    let choice = selected.choice.clone();
    if size_m >= choice.limit_m {
        return Err(cut.invalid(&format!(
            "{} must be smaller than {} mm here",
            cut.names().1,
            choice.limit_m * 1000.
        )));
    }
    let (reference, adds_reference) = {
        let (kind, role) = create.selection.kind_and_role();
        reference(doc, kind, &role, &choice.target_feature)?
    };
    let length = Length::from_meters(size_m);
    let definition = cut.definition(
        reference.kind,
        &choice.target_feature,
        reference.ref_id.as_str(),
        length,
        Some(create.size.into()),
    );
    let reference_id = reference.ref_id.as_str().to_string();
    let mut operations = Vec::new();
    if adds_reference {
        operations.push(PatchOperation::AddSemanticRef {
            topo_ref: Box::new(reference),
        });
    }
    operations.push(PatchOperation::AddFeature {
        node: FeatureNode::new(&state.suggested_feature_id, create.name, definition),
        position: FeaturePosition::end(),
    });
    let patch =
        DesignPatch::new(operations).with_revision_precondition(&document_design_state(doc))?;
    opencad_ai::ensure_patch_valid(&opencad_file::dry_run_patch_document(doc, &patch))?;
    let mut candidate = doc.clone();
    apply_patch_to_document(&mut candidate, &patch)?;
    let (evidence, after) = verified(&candidate, kernel)?;

    // Measure the authored feature, not the trial: its reference must have
    // selected the reviewed edges.
    let body = |id: &str| {
        after
            .model
            .outputs
            .get(id)
            .and_then(|o| o.body.clone())
            .ok_or_else(|| cut.invalid("missing physical body"))
    };
    let (input, output) = (
        body(&choice.target_feature)?,
        body(&state.suggested_feature_id)?,
    );
    let bounds = kernel.bounding_box(&input)?;
    let before = kernel.mass_properties(&input, 1.)?;
    let removal = selected.check(kernel, &before, &bounds, &output, size_m)?;
    let rounded = kernel.bounding_box(&output)?;
    if (0..3).any(|i| {
        (bounds.min[i] - rounded.min[i]).abs() > 3e-7
            || (bounds.max[i] - rounded.max[i]).abs() > 3e-7
    }) {
        return Err(cut.invalid("the outer size changed"));
    }
    let mesh = kernel.tessellate(&output, &opencad_geometry::TessellationSettings::default())?;
    opencad_feature::seated_standard_hole::validate_owned_hole_mesh(&mesh)?;
    Ok(EdgePlan {
        feature_id: state.suggested_feature_id,
        choice,
        reference_id,
        adds_reference,
        size_m,
        removed_volume_m3: removal.volume_m3,
        volume_m3: before.volume_m3 - removal.volume_m3,
        patch,
        evidence,
    })
}

pub(crate) fn apply<K: GeometryKernel>(
    cut: EdgeCut,
    doc: &mut OcadDocument,
    create: &EdgeCreate,
    history: &mut DocumentHistory,
    kernel: &K,
) -> Result<FeatureEditResult> {
    let plan = plan(cut, doc, create, kernel)?;
    let label = format!("Create admitted {}", cut.names().0);
    commit(doc, &plan.patch, plan.evidence, history, &label)
}

/// Apply a verified patch and record it, changing nothing on failure.
pub(crate) fn commit(
    doc: &mut OcadDocument,
    patch: &DesignPatch,
    evidence: EditorEvidence,
    history: &mut DocumentHistory,
    label: &str,
) -> Result<FeatureEditResult> {
    let mut candidate = doc.clone();
    let mut next = history.clone();
    apply_patch_with_history(&mut candidate, patch, &mut next, label)?;
    let result = FeatureEditResult {
        tree: feature_tree(&candidate)?,
        history: DocumentHistoryState::new(next.clone()),
        evidence,
    };
    *doc = candidate;
    *history = next;
    Ok(result)
}

pub(crate) fn plan_document(cut: EdgeCut, path: &str, create: &EdgeCreate) -> Result<EdgePlan> {
    let mut doc = read_ocad(path)?;
    let mut plan = plan(
        cut,
        &doc,
        create,
        &opencad_kernel_occt::OcctGeometryKernel::new(),
    )?;
    apply_patch_to_document(&mut doc, &plan.patch)?;
    plan.evidence = verify_editor_document_native(&doc)?;
    Ok(plan)
}

pub(crate) fn apply_document(
    cut: EdgeCut,
    path: &str,
    create: &EdgeCreate,
    history: Option<DocumentHistory>,
) -> Result<FeatureEditResult> {
    let mut doc = read_ocad(path)?;
    let result = apply(
        cut,
        &mut doc,
        create,
        &mut history.unwrap_or_default(),
        &opencad_kernel_occt::OcctGeometryKernel::new(),
    )?;
    publish(path, &doc, create.document_id, create.revision)?;
    Ok(result)
}

/// Verify natively and write, unless the file changed since it was reviewed.
pub(crate) fn publish(
    path: &str,
    doc: &OcadDocument,
    document_id: &str,
    revision: &str,
) -> Result<()> {
    verify_editor_document_native(doc)?;
    let current = read_ocad(path)?;
    if current.metadata.id.as_str() != document_id || feature_tree(&current)?.revision != revision {
        return Err(OpenCadError::validation(
            "document changed during verification",
        ));
    }
    write_ocad(path, doc)
}
