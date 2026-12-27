//! Revision-guarded authored sketch forms, shared by Tauri and Agent API.
use crate::editor::{
    feature_tree, verify_editor_document, verify_editor_document_native, EditorEvidence,
    FeatureEditResult,
};
use crate::sketch_workplanes::{
    admitted_datum_planes_with_kernel, resolved_frame, ResolvedSketchFrame,
};
use opencad_ai::{DesignPatch, PatchOperation};
use opencad_core::{ConstraintId, EntityId, Expression, OpenCadError, Result};
use opencad_feature::FeatureDefinition;
use opencad_file::{
    apply_patch_with_history, document_design_state, read_ocad, write_ocad, DocumentHistory,
    DocumentHistoryState, OcadDocument,
};
use opencad_geometry::GeometryKernel;
use opencad_sketch::{
    CircleEntity, Constraint, Coord, DistanceTarget, EllipseEntity, EntityBase, EntityRef,
    EqualTarget, LineEntity, PointEntity, Sketch, SketchEntity, Workplane,
};
use serde::{Deserialize, Serialize};
mod arc;
mod curve_edit;
mod ellipse_axes;
mod line_angle;
mod release_arc;
mod round_corner;
pub use curve_edit::{
    inspect_document_curve_edit, sketch_curve_edit_options_with_kernel, SketchCurveEditEffect,
    SketchCurveEditOptions, SketchCurveEditQuery, SketchCurveTargets,
};
pub use round_corner::SketchCornerTargets;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SketchEditorState {
    pub document_id: String,
    pub revision: String,
    pub sketches: Vec<SketchEditorRow>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SketchEditorRow {
    pub source: Sketch,
    pub solved: Sketch,
    pub workplane_label: String,
    pub resolved_frame: ResolvedSketchFrame,
    pub constraint_targets: SketchConstraintTargets,
    pub corner_targets: SketchCornerTargets,
    /// Arcs with stored angles that `release_arc` accepts (ADR-144).
    pub releasable_arcs: Vec<String>,
    pub suggested_constraint_id: String,
    pub construction_targets: Vec<SketchConstructionTarget>,
    pub curve_edit_targets: SketchCurveTargets,
    pub offset_targets: Vec<String>,
}
/// Disposable source eligibility, independent of constraint-target admission.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SketchConstructionTarget {
    pub id: String,
    pub kind: String,
    pub construction: bool,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SketchClosedProfile {
    pub profile_ref: String,
    pub entity_ids: Vec<String>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SketchProfileConsumer {
    pub feature_id: String,
    pub profile_ref: String,
    pub suppressed: bool,
}
/// Prepared backend loops, never frontend-inferred eligibility or bindings.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SketchProfileEffect {
    pub before: Vec<SketchClosedProfile>,
    pub after: Vec<SketchClosedProfile>,
    pub consumers: Vec<SketchProfileConsumer>,
}
/// Disposable source catalogue; the planner still rechecks every target.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SketchConstraintTargets {
    pub points: Vec<String>,
    pub lines: Vec<String>,
    pub circles: Vec<String>,
    pub arcs: Vec<String>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SketchEdit {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub document_id: Option<String>,
    pub revision: String,
    pub sketch_id: String,
    pub operations: Vec<SketchForm>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
pub enum SketchForm {
    Point {
        id: String,
        x: String,
        y: String,
        create: bool,
    },
    Line {
        id: String,
        start: String,
        end: String,
        construction: bool,
    },
    Rectangle {
        id: String,
        x1: String,
        y1: String,
        x2: String,
        y2: String,
        construction: bool,
    },
    Arc {
        id: String,
        center_x: String,
        center_y: String,
        /// Coordinates of a new start point; leave out with `start_point`.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        start_x: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        start_y: String,
        /// Existing authored point to start from (ADR-127).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        start_point: Option<String>,
        /// Direction of a new end point; leave out with `end_point`.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        end_direction_x: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        end_direction_y: String,
        /// Existing authored point on the arc to end at (ADR-127).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        end_point: Option<String>,
        /// Store no angles, so that the arc turns with the curves at its ends (ADR-143).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        follow_ends: bool,
        clockwise: bool,
        close_sector: bool,
        construction: bool,
    },
    Circle {
        id: String,
        center: String,
        radius: String,
        construction: bool,
        create: bool,
    },
    Ellipse {
        id: String,
        center: String,
        major_radius: String,
        minor_radius: String,
        axis_angle: String,
        construction: bool,
        create: bool,
    },
    EllipseAxes {
        id: String,
        center_x: String,
        center_y: String,
        major_x: String,
        major_y: String,
        through_x: String,
        through_y: String,
        construction: bool,
    },
    Construction {
        id: String,
        construction: bool,
    },
    CurveEdit {
        target_id: String,
        cutter_id: String,
        mode: opencad_sketch::curve_edit::CurveEditMode,
        end: opencad_sketch::curve_edit::CurveEditEnd,
        new_point_id: String,
        intersection_index: usize,
        #[serde(default)]
        remove_constraints: Vec<String>,
    },
    Horizontal {
        id: String,
        line: String,
    },
    Vertical {
        id: String,
        line: String,
    },
    Coincident {
        id: String,
        a: String,
        b: String,
    },
    Distance {
        id: String,
        a: String,
        b: String,
        expr: String,
    },
    Radius {
        id: String,
        target: String,
        expr: String,
    },
    /// The size across a circle.
    Diameter {
        id: String,
        target: String,
        expr: String,
    },
    /// The point is on the line or its extension (ADR-139).
    PointOnLine {
        id: String,
        point: String,
        line: String,
    },
    /// The line touches the circle or arc without a corner (ADR-132).
    Tangent {
        id: String,
        line: String,
        curve: String,
    },
    /// Lines `a` and `b` run in the same or opposite direction.
    Parallel {
        id: String,
        a: String,
        b: String,
    },
    /// Lines `a` and `b` are at a right angle.
    Perpendicular {
        id: String,
        a: String,
        b: String,
    },
    /// Lines `a` and `b` have the same length.
    EqualLength {
        id: String,
        a: String,
        b: String,
    },
    /// The angle seen between lines `a` and `b` (ADR-137).
    Angle {
        id: String,
        a: String,
        b: String,
        expr: String,
    },
    /// Circles or arcs `a` and `b` have the same radius.
    EqualRadius {
        id: String,
        a: String,
        b: String,
    },
    /// The point is halfway between the ends of the line.
    Midpoint {
        id: String,
        point: String,
        line: String,
    },
    /// Points `a` and `b` mirror each other across the line.
    Symmetric {
        id: String,
        a: String,
        b: String,
        line: String,
    },
    /// Replace the corner of two lines with a tangent arc `id` (ADR-133).
    /// Let an arc with stored angles turn with the lines at its ends (ADR-144).
    ReleaseArc {
        id: String,
    },
    RoundCorner {
        id: String,
        /// Point that exactly two ordinary lines share.
        corner: String,
        radius: String,
    },
    RemoveConstraint {
        id: String,
    },
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SketchEditPlan {
    pub edit: SketchEdit,
    pub patch: DesignPatch,
    pub state: SketchEditorState,
    pub evidence: EditorEvidence,
    pub profile_effect: SketchProfileEffect,
    pub curve_edit_effect: Option<SketchCurveEditEffect>,
}

fn construction_kind(sketch: &Sketch, entity: &SketchEntity) -> Option<&'static str> {
    match entity {
        SketchEntity::Point(_) if point_constraint_allowed(sketch, entity.id().as_str()) => {
            Some("point")
        }
        SketchEntity::Line(_) => Some("line"),
        SketchEntity::Circle(_) => Some("circle"),
        SketchEntity::Ellipse(_) => Some("ellipse"),
        SketchEntity::Arc(_) => Some("arc"),
        _ => None,
    }
}
fn closed_profiles(sketch: &Sketch) -> Result<Vec<SketchClosedProfile>> {
    let mut prepared = sketch.clone();
    opencad_feature::prepare_sketch(&mut prepared)?;
    Ok(prepared
        .profiles
        .iter()
        .filter(|p| p.is_closed())
        .map(|p| SketchClosedProfile {
            profile_ref: p.profile_ref.clone().unwrap_or_else(|| p.id.clone()),
            entity_ids: p.entity_ids.iter().map(|id| id.as_str().into()).collect(),
        })
        .collect())
}
fn profile_consumers(doc: &OcadDocument, sketch_id: &str) -> Vec<SketchProfileConsumer> {
    let owners: Vec<_> = doc
        .feature_nodes
        .iter()
        .filter(|n| n.definition.sketch_output_id() == Some(sketch_id))
        .map(|n| n.id.as_str())
        .collect();
    doc.feature_nodes
        .iter()
        .flat_map(|node| {
            node.definition
                .profile_inputs()
                .into_iter()
                .filter(|(owner, _)| owners.contains(owner))
                .map(|(_, reference)| SketchProfileConsumer {
                    feature_id: node.id.clone(),
                    profile_ref: reference.into(),
                    suppressed: node.suppressed,
                })
        })
        .collect()
}

fn point_constraint_allowed(sketch: &Sketch, id: &str) -> bool {
    matches!(sketch.find_entity(id), Some(SketchEntity::Point(_)))
        && !sketch.entities.iter().any(|e| {
            matches!(e, SketchEntity::CubicBezier(c) if c.control_points.iter().any(|p| p.as_str()==id))
        })
}
/// Whether both can be constrained together.  An end of the line itself could
/// only meet such a constraint by collapsing something.
fn point_beside_line(sketch: &Sketch, point: &str, line: &str) -> Result<bool> {
    let Some(SketchEntity::Line(ends)) = sketch.find_entity(line) else {
        return Ok(false);
    };
    if [&ends.start, &ends.end]
        .iter()
        .any(|id| id.as_str() == point)
    {
        return Err(OpenCadError::validation(format!(
            "'{point}' is an end of '{line}'; choose another point or line"
        )));
    }
    Ok(point_constraint_allowed(sketch, point))
}
fn constraint_targets(sketch: &Sketch) -> SketchConstraintTargets {
    let mut targets = SketchConstraintTargets {
        points: Vec::new(),
        lines: Vec::new(),
        circles: Vec::new(),
        arcs: Vec::new(),
    };
    for entity in &sketch.entities {
        let id = entity.id().as_str();
        match entity {
            SketchEntity::Point(_) if point_constraint_allowed(sketch, id) => {
                targets.points.push(id.into());
            }
            SketchEntity::Line(_) => targets.lines.push(id.into()),
            SketchEntity::Circle(_) => targets.circles.push(id.into()),
            SketchEntity::Arc(_) => targets.arcs.push(id.into()),
            _ => {}
        }
    }
    targets
}
fn suggested_constraint_id(sketch: &Sketch) -> String {
    let mut n = 1;
    while sketch
        .constraints
        .iter()
        .any(|c| c.id().as_str() == format!("con:control_{n}"))
    {
        n += 1;
    }
    format!("con:control_{n}")
}

fn authored<'a>(doc: &'a OcadDocument, id: &str) -> Result<&'a Sketch> {
    let sketch = doc
        .sketches
        .iter()
        .find(|s| s.id.as_str() == id)
        .ok_or_else(|| OpenCadError::validation("unknown authored sketch"))?;
    let owners = doc
        .feature_nodes
        .iter()
        .filter(|n| {
            !n.suppressed
                && matches!(&n.definition, FeatureDefinition::Sketch(s) if s.sketch_id==id)
        })
        .count();
    if owners != 1 {
        return Err(OpenCadError::validation(
            "sketch editor requires one active authored owner",
        ));
    }
    match &sketch.workplane {
        Workplane::Global { .. } => {}
        Workplane::DatumPlane { feature_id } => {
            opencad_feature::datum::admitted_sketch_datum_chain(
                feature_id,
                doc.feature_nodes.iter(),
            )?;
        }
        _ => {
            return Err(OpenCadError::validation(
                "unsupported sketch editor workplane",
            ))
        }
    }
    Ok(sketch)
}
pub fn sketch_editor_state(doc: &OcadDocument) -> Result<SketchEditorState> {
    sketch_editor_state_with_kernel(doc, &opencad_kernel_occt::OcctGeometryKernel::new())
}
pub fn sketch_editor_state_with_kernel<K: GeometryKernel>(
    doc: &OcadDocument,
    kernel: &K,
) -> Result<SketchEditorState> {
    let values = opencad_graph::evaluate_param_graph_strict(&doc.parameters)?;
    // Diagnose the actual sketch solve before datum-frame regeneration can
    // obscure a rejected candidate with a downstream profile/solid error.
    let mut admitted = Vec::new();
    for sketch in &doc.sketches {
        if authored(doc, sketch.id.as_str()).is_ok() {
            admitted.push((
                sketch,
                opencad_feature::param_apply::solved_sketch_copy(sketch, &values)?,
            ));
        }
    }
    let datums = admitted_datum_planes_with_kernel(doc, kernel)?;
    let mut sketches = Vec::new();
    for (sketch, mut solved) in admitted {
        let angles = solved.entities.iter().map(|entity| match entity {
            SketchEntity::Arc(arc) => opencad_sketch::solve::arc_angles(&solved, arc).map(Some),
            _ => Ok(None),
        });
        let angles = angles.collect::<Result<Vec<_>>>()?;
        for (entity, angles) in solved.entities.iter_mut().zip(angles) {
            if let (SketchEntity::Arc(arc), Some((start, end))) = (&mut *entity, angles) {
                arc.start_angle = Some(Coord::Literal(start));
                arc.end_angle = Some(Coord::Literal(end));
            }
            if let SketchEntity::Ellipse(e) = entity {
                let [a, b, angle] = opencad_sketch::solve::ellipse_parameters(e)?;
                e.major_radius = Coord::Literal(a);
                e.minor_radius = Coord::Literal(b);
                e.axis_angle = Coord::Literal(angle);
            }
        }
        let (workplane_label, resolved_frame) = match &sketch.workplane {
            Workplane::Global { plane } => {
                (format!("{plane:?}"), resolved_frame(&sketch.workplane)?)
            }
            Workplane::DatumPlane { feature_id } => {
                let plane = datums
                    .iter()
                    .find(|p| &p.feature_id == feature_id)
                    .ok_or_else(|| OpenCadError::validation("sketch datum frame unavailable"))?;
                (format!("Datum · {}", plane.name), plane.frame.clone())
            }
            _ => {
                return Err(OpenCadError::validation(
                    "unsupported sketch editor workplane",
                ))
            }
        };
        sketches.push(SketchEditorRow {
            offset_targets: curve_edit::targets(doc, sketch)?
                .cutters
                .into_iter()
                .filter(|id| {
                    sketch.find_entity(id).is_some_and(|e| {
                        !e.is_construction()
                            && match e {
                                SketchEntity::Arc(a) => {
                                    a.start_point.is_some() && a.end_point.is_some()
                                }
                                _ => true,
                            }
                    })
                })
                .collect(),
            curve_edit_targets: curve_edit::targets(doc, sketch)?,
            constraint_targets: constraint_targets(sketch),
            corner_targets: round_corner::targets(sketch)?,
            releasable_arcs: release_arc::targets(sketch),
            suggested_constraint_id: suggested_constraint_id(sketch),
            construction_targets: sketch
                .entities
                .iter()
                .filter_map(|entity| {
                    construction_kind(sketch, entity).map(|kind| SketchConstructionTarget {
                        id: entity.id().as_str().into(),
                        kind: kind.into(),
                        construction: entity.is_construction(),
                    })
                })
                .collect(),
            source: sketch.clone(),
            solved,
            workplane_label,
            resolved_frame,
        });
    }
    Ok(SketchEditorState {
        document_id: doc.metadata.id.as_str().into(),
        revision: feature_tree(doc)?.revision,
        sketches,
    })
}
pub fn inspect_document_sketches(path: &str) -> Result<SketchEditorState> {
    sketch_editor_state(&read_ocad(path)?)
}
fn coord(doc: &OcadDocument, expr: &str, angle: bool) -> Result<Coord> {
    let names = opencad_graph::parameter_names_in_expr(expr);
    let has_units = expr.split(|c: char| !c.is_alphabetic()).any(|u| {
        if angle {
            matches!(
                u,
                "deg" | "rad" | "degree" | "degrees" | "radian" | "radians"
            )
        } else {
            matches!(u, "m" | "mm" | "cm" | "in")
        }
    });
    if names.is_empty() && !has_units {
        return Err(OpenCadError::validation(
            "sketch inputs require explicit units or same-kind parameters",
        ));
    }
    for name in names {
        let is_angle = name.ends_with("_rad") || name.ends_with("_deg") || name.contains("angle");
        if is_angle != angle {
            return Err(OpenCadError::validation(
                "sketch input parameter unit kind mismatch",
            ));
        }
    }
    let values = opencad_graph::evaluate_param_graph_strict(&doc.parameters)?;
    let value = if angle {
        opencad_graph::eval_angle_expr_strict(expr, &values)?
    } else {
        opencad_graph::eval_length_expr_strict(expr, &values)?
    };
    if !value.is_finite() || value.abs() > 1e6 {
        return Err(OpenCadError::validation(
            "sketch coordinate outside finite bounded SI range",
        ));
    }
    Coord::expr(expr)
}
fn base(id: &str, construction: bool) -> Result<EntityBase> {
    Ok(EntityBase {
        id: EntityId::new(id)?,
        construction,
    })
}
// Opposite-corner intent becomes ordinary authored geometry, not a persisted
// rectangle helper or an inferred associative constraint group.
fn rectangle_entities(
    doc: &OcadDocument,
    sketch: &Sketch,
    id: &str,
    corners: [[&str; 2]; 2],
    construction: bool,
) -> Result<Vec<SketchEntity>> {
    base(id, false)?;
    if sketch.find_entity(id).is_some() {
        return Err(OpenCadError::validation(
            "rectangle source ID prefix already exists",
        ));
    }
    let values = opencad_graph::evaluate_param_graph_strict(&doc.parameters)?;
    let mut x = [
        coord(doc, corners[0][0], false)?,
        coord(doc, corners[1][0], false)?,
    ];
    let mut y = [
        coord(doc, corners[0][1], false)?,
        coord(doc, corners[1][1], false)?,
    ];
    let xs = [
        opencad_graph::eval_length_expr_strict(corners[0][0], &values)?,
        opencad_graph::eval_length_expr_strict(corners[1][0], &values)?,
    ];
    let ys = [
        opencad_graph::eval_length_expr_strict(corners[0][1], &values)?,
        opencad_graph::eval_length_expr_strict(corners[1][1], &values)?,
    ];
    if !(xs[1] - xs[0]).abs().is_finite()
        || !(ys[1] - ys[0]).abs().is_finite()
        || (xs[1] - xs[0]).abs() <= 0.
        || (ys[1] - ys[0]).abs() <= 0.
    {
        return Err(OpenCadError::validation(
            "rectangle requires finite positive width and height (m)",
        ));
    }
    if xs[0] > xs[1] {
        x.swap(0, 1);
    }
    if ys[0] > ys[1] {
        y.swap(0, 1);
    }
    let ids: [String; 4] = std::array::from_fn(|i| format!("{id}_p{i}"));
    let coordinates = [
        (&x[0], &y[0]),
        (&x[1], &y[0]),
        (&x[1], &y[1]),
        (&x[0], &y[1]),
    ];
    let mut entities = Vec::with_capacity(8);
    for (i, (x, y)) in coordinates.into_iter().enumerate() {
        entities.push(SketchEntity::Point(PointEntity {
            base: base(&ids[i], false)?,
            x: x.clone(),
            y: y.clone(),
        }));
    }
    for i in 0..4 {
        entities.push(SketchEntity::Line(LineEntity {
            base: base(&format!("{id}_e{i}"), construction)?,
            start: EntityId::new(&ids[i])?,
            end: EntityId::new(&ids[(i + 1) % 4])?,
        }));
    }
    Ok(entities)
}

fn sketch_patch(doc: &OcadDocument, edit: &SketchEdit) -> Result<DesignPatch> {
    if feature_tree(doc)?.revision != edit.revision {
        return Err(OpenCadError::validation("stale sketch source revision"));
    }
    let sketch = authored(doc, &edit.sketch_id)?;
    if edit
        .document_id
        .as_deref()
        .is_some_and(|id| id != doc.metadata.id.as_str())
        || ((matches!(sketch.workplane, Workplane::DatumPlane { .. })
            || edit.operations.iter().any(|form| {
                matches!(
                    form,
                    SketchForm::Arc { .. }
                        | SketchForm::EllipseAxes { .. }
                        | SketchForm::CurveEdit { .. }
                        | SketchForm::RoundCorner { .. }
                        | SketchForm::ReleaseArc { .. }
                )
            }))
            && edit.document_id.as_deref() != Some(doc.metadata.id.as_str()))
    {
        return Err(OpenCadError::validation(
            "sketch edit document identity required or mismatched",
        ));
    }
    if edit.operations.is_empty() || edit.operations.len() > 64 {
        return Err(OpenCadError::validation(
            "sketch form batch must contain 1..64 operations",
        ));
    }
    if edit
        .operations
        .iter()
        .any(|form| matches!(form, SketchForm::CurveEdit { .. }))
    {
        if edit.operations.len() != 1 {
            return Err(OpenCadError::validation(
                "curve edit must be the sole sketch form operation",
            ));
        }
        return curve_edit::patch(doc, edit);
    }
    if edit
        .operations
        .iter()
        .any(|form| matches!(form, SketchForm::RoundCorner { .. }))
    {
        return round_corner::patch(doc, edit);
    }
    if edit
        .operations
        .iter()
        .any(|form| matches!(form, SketchForm::ReleaseArc { .. }))
    {
        return release_arc::patch(doc, edit);
    }
    let mut ops = Vec::new();
    for form in &edit.operations {
        let sketch = authored(doc, &edit.sketch_id)?;
        if matches!(form, SketchForm::EllipseAxes { .. }) {
            for entity in ellipse_axes::entities(doc, sketch, form)? {
                ops.push(PatchOperation::AddSketchEntity {
                    sketch_id: edit.sketch_id.clone(),
                    entity,
                });
            }
            continue;
        }
        if matches!(form, SketchForm::Arc { .. }) {
            for entity in arc::entities(doc, sketch, form)? {
                ops.push(PatchOperation::AddSketchEntity {
                    sketch_id: edit.sketch_id.clone(),
                    entity,
                });
            }
            continue;
        }
        if let SketchForm::Rectangle {
            id,
            x1,
            y1,
            x2,
            y2,
            construction,
        } = form
        {
            for entity in rectangle_entities(doc, sketch, id, [[x1, y1], [x2, y2]], *construction)?
            {
                ops.push(PatchOperation::AddSketchEntity {
                    sketch_id: edit.sketch_id.clone(),
                    entity,
                });
            }
            continue;
        }
        if let SketchForm::Point { id, .. } | SketchForm::Construction { id, .. } = form {
            if sketch.entities.iter().any(|e| matches!(e, SketchEntity::CubicBezier(c) if c.base.id.as_str()==id || c.control_points.iter().any(|p| p.as_str()==id))) {
                return Err(OpenCadError::validation("cubic/NURBS editing remains separately gated"));
            }
        }
        if let SketchForm::Construction { id, .. } = form {
            if sketch
                .find_entity(id)
                .and_then(|e| construction_kind(sketch, e))
                .is_none()
            {
                return Err(OpenCadError::validation(
                    "unsupported construction entity in sketch editor",
                ));
            }
        }
        if let SketchForm::Circle { radius, .. }
        | SketchForm::Radius { expr: radius, .. }
        | SketchForm::Diameter { expr: radius, .. }
        | SketchForm::Distance { expr: radius, .. } = form
        {
            coord(doc, radius, false)?;
            let values = opencad_graph::evaluate_param_graph_strict(&doc.parameters)?;
            if opencad_graph::eval_length_expr_strict(radius, &values)? <= 0.0 {
                return Err(OpenCadError::validation("radius/distance must be positive"));
            }
        }
        if matches!(form, SketchForm::Line { start, end, .. } if start == end) {
            return Err(OpenCadError::validation(
                "a line needs two different end points",
            ));
        }
        let entity = match form {
            SketchForm::Point { id, x, y, .. } => Some(SketchEntity::Point(PointEntity {
                base: base(id, false)?,
                x: coord(doc, x, false)?,
                y: coord(doc, y, false)?,
            })),
            SketchForm::Line {
                id,
                start,
                end,
                construction,
            } => Some(SketchEntity::Line(LineEntity {
                base: base(id, *construction)?,
                start: EntityId::new(start)?,
                end: EntityId::new(end)?,
            })),
            SketchForm::Circle {
                id,
                center,
                radius,
                construction,
                ..
            } => Some(SketchEntity::Circle(CircleEntity {
                base: base(id, *construction)?,
                center: EntityId::new(center)?,
                radius: coord(doc, radius, false)?,
            })),
            SketchForm::Ellipse {
                id,
                center,
                major_radius,
                minor_radius,
                axis_angle,
                construction,
                ..
            } => Some(SketchEntity::Ellipse(EllipseEntity {
                base: base(id, *construction)?,
                center: EntityId::new(center)?,
                major_radius: coord(doc, major_radius, false)?,
                minor_radius: coord(doc, minor_radius, false)?,
                axis_angle: coord(doc, axis_angle, true)?,
                resolved_parameters: None,
            })),
            _ => None,
        };
        if let Some(mut entity) = entity {
            let create = match form {
                SketchForm::Point { create, .. }
                | SketchForm::Circle { create, .. }
                | SketchForm::Ellipse { create, .. } => *create,
                _ => true,
            };
            if !create {
                let old = authored(doc, &edit.sketch_id)?
                    .find_entity(entity.id().as_str())
                    .ok_or_else(|| OpenCadError::validation("missing authored entity"))?;
                if matches!(entity, SketchEntity::Point(_)) {
                    entity.set_construction(old.is_construction());
                }
            }
            ops.push(if create {
                PatchOperation::AddSketchEntity {
                    sketch_id: edit.sketch_id.clone(),
                    entity,
                }
            } else {
                PatchOperation::ReplaceSketchEntity {
                    sketch_id: edit.sketch_id.clone(),
                    entity,
                }
            });
            continue;
        }
        let constraint = match form {
            SketchForm::Horizontal { id, line } => Some(Constraint::Horizontal {
                id: ConstraintId::new(id)?,
                line: EntityId::new(line)?,
            }),
            SketchForm::Vertical { id, line } => Some(Constraint::Vertical {
                id: ConstraintId::new(id)?,
                line: EntityId::new(line)?,
            }),
            SketchForm::Coincident { id, a, b } => Some(Constraint::Coincident {
                id: ConstraintId::new(id)?,
                a: EntityRef::Entity(EntityId::new(a)?),
                b: EntityRef::Entity(EntityId::new(b)?),
            }),
            SketchForm::Distance { id, a, b, expr } => {
                coord(doc, expr, false)?;
                Some(Constraint::Distance {
                    id: ConstraintId::new(id)?,
                    target: DistanceTarget::PointToPoint {
                        a: EntityId::new(a)?,
                        b: EntityId::new(b)?,
                    },
                    expr: Expression::new(expr)?,
                })
            }
            SketchForm::Radius { id, target, expr } => {
                coord(doc, expr, false)?;
                Some(Constraint::Radius {
                    id: ConstraintId::new(id)?,
                    target: EntityId::new(target)?,
                    expr: Expression::new(expr)?,
                })
            }
            SketchForm::Diameter { id, target, expr } => {
                coord(doc, expr, false)?;
                Some(Constraint::Diameter {
                    id: ConstraintId::new(id)?,
                    target: EntityId::new(target)?,
                    expr: Expression::new(expr)?,
                })
            }
            SketchForm::PointOnLine { id, point, line } => Some(Constraint::PointOnLine {
                id: ConstraintId::new(id)?,
                point: EntityId::new(point)?,
                line: EntityId::new(line)?,
            }),
            SketchForm::Tangent { id, line, curve } => Some(Constraint::Tangent {
                id: ConstraintId::new(id)?,
                line: EntityId::new(line)?,
                curve: EntityId::new(curve)?,
            }),
            SketchForm::Parallel { id, a, b } => Some(Constraint::Parallel {
                id: ConstraintId::new(id)?,
                line_a: EntityId::new(a)?,
                line_b: EntityId::new(b)?,
            }),
            SketchForm::Perpendicular { id, a, b } => Some(Constraint::Perpendicular {
                id: ConstraintId::new(id)?,
                line_a: EntityId::new(a)?,
                line_b: EntityId::new(b)?,
            }),
            SketchForm::EqualLength { id, a, b } => Some(Constraint::Equal {
                id: ConstraintId::new(id)?,
                a: EqualTarget::LineLength(EntityId::new(a)?),
                b: EqualTarget::LineLength(EntityId::new(b)?),
            }),
            SketchForm::Midpoint { id, point, line } => Some(Constraint::Midpoint {
                id: ConstraintId::new(id)?,
                point: EntityId::new(point)?,
                line: EntityId::new(line)?,
            }),
            SketchForm::Symmetric { id, a, b, line } => Some(Constraint::Symmetric {
                id: ConstraintId::new(id)?,
                a: EntityId::new(a)?,
                b: EntityId::new(b)?,
                line: EntityId::new(line)?,
            }),
            SketchForm::EqualRadius { id, a, b } => Some(Constraint::Equal {
                id: ConstraintId::new(id)?,
                a: EqualTarget::Radius(EntityId::new(a)?),
                b: EqualTarget::Radius(EntityId::new(b)?),
            }),
            SketchForm::Angle { id, a, b, expr } => Some(line_angle::constraint(
                doc,
                &edit.sketch_id,
                id,
                [a, b],
                expr,
            )?),
            _ => None,
        };
        if let Some(constraint) = constraint {
            ops.push(PatchOperation::AddSketchConstraint {
                sketch_id: edit.sketch_id.clone(),
                constraint,
            });
        } else {
            ops.push(match form {
                SketchForm::Construction { id, construction } => {
                    PatchOperation::SetSketchConstruction {
                        sketch_id: edit.sketch_id.clone(),
                        entity_id: id.clone(),
                        construction: *construction,
                    }
                }
                SketchForm::RemoveConstraint { id } => PatchOperation::RemoveSketchConstraint {
                    sketch_id: edit.sketch_id.clone(),
                    constraint_id: id.clone(),
                },
                _ => return Err(OpenCadError::validation("unsupported sketch form")),
            });
        }
    }
    if ops.len() > 64 {
        return Err(OpenCadError::validation(
            "expanded sketch form batch must contain at most 64 source operations",
        ));
    }
    DesignPatch::new(ops).with_revision_precondition(&document_design_state(doc))
}
pub fn plan_sketch_edit_with_kernel<K: GeometryKernel>(
    doc: &OcadDocument,
    edit: &SketchEdit,
    kernel: &K,
) -> Result<SketchEditPlan> {
    let patch = sketch_patch(doc, edit)?;
    let dry = opencad_file::dry_run_patch_document(doc, &patch);
    opencad_ai::ensure_patch_valid(&dry)?;
    let mut candidate = doc.clone();
    opencad_file::apply_patch_to_document(&mut candidate, &patch)?;
    let source = authored(&candidate, &edit.sketch_id)?;
    for form in &edit.operations {
        let allowed = match form {
            SketchForm::Horizontal { line, .. } | SketchForm::Vertical { line, .. } => {
                matches!(source.find_entity(line), Some(SketchEntity::Line(_)))
            }
            SketchForm::PointOnLine { point, line, .. }
            | SketchForm::Midpoint { point, line, .. } => point_beside_line(source, point, line)?,
            SketchForm::Symmetric { a, b, line, .. } => {
                if a == b {
                    return Err(OpenCadError::validation(
                        "symmetry requires two different points",
                    ));
                }
                point_beside_line(source, a, line)? && point_beside_line(source, b, line)?
            }
            SketchForm::Angle { id, .. } => {
                line_angle::verify(&candidate, source, id)?;
                true
            }
            SketchForm::EqualRadius { a, b, .. } => {
                let curve = |id| {
                    matches!(
                        source.find_entity(id),
                        Some(SketchEntity::Circle(_) | SketchEntity::Arc(_))
                    )
                };
                a != b && curve(a) && curve(b)
            }
            SketchForm::Parallel { a, b, .. }
            | SketchForm::Perpendicular { a, b, .. }
            | SketchForm::EqualLength { a, b, .. } => {
                let line = |id| matches!(source.find_entity(id), Some(SketchEntity::Line(_)));
                if a == b {
                    return Err(OpenCadError::validation(
                        "constraint requires two different lines",
                    ));
                }
                line(a) && line(b)
            }
            SketchForm::Coincident { a, b, .. } | SketchForm::Distance { a, b, .. } => {
                point_constraint_allowed(source, a) && point_constraint_allowed(source, b)
            }
            SketchForm::Radius { target, .. } | SketchForm::Diameter { target, .. } => {
                matches!(
                    source.find_entity(target),
                    Some(SketchEntity::Circle(_) | SketchEntity::Arc(_))
                )
            }
            SketchForm::Tangent { line, curve, .. } => {
                matches!(source.find_entity(line), Some(SketchEntity::Line(_)))
                    && matches!(
                        source.find_entity(curve),
                        Some(SketchEntity::Circle(_) | SketchEntity::Arc(_))
                    )
            }
            _ => true,
        };
        if !allowed {
            return Err(OpenCadError::validation(
                "constraint requires admitted authored point/line/circle/arc targets",
            ));
        }
    }
    // Explicitly solve every admitted sketch, including unconsumed construction geometry.
    let state = sketch_editor_state_with_kernel(&candidate, kernel)?;
    let curve_edit_effect = curve_edit::effect(doc, edit, &state)?;
    let evidence = if dry.impact.no_op {
        EditorEvidence {
            no_op: true,
            volume_m3: None,
            bounds_size_m: None,
            regenerated: Vec::new(),
        }
    } else {
        verify_editor_document(&candidate, kernel)?
    };
    Ok(SketchEditPlan {
        edit: edit.clone(),
        patch,
        state,
        evidence,
        curve_edit_effect,
        profile_effect: SketchProfileEffect {
            before: closed_profiles(authored(doc, &edit.sketch_id)?)?,
            after: closed_profiles(source)?,
            consumers: profile_consumers(doc, &edit.sketch_id),
        },
    })
}
pub fn apply_sketch_edit_with_kernel<K: GeometryKernel>(
    doc: &mut OcadDocument,
    edit: &SketchEdit,
    history: &mut DocumentHistory,
    kernel: &K,
) -> Result<FeatureEditResult> {
    let plan = plan_sketch_edit_with_kernel(doc, edit, kernel)?;
    let mut candidate = doc.clone();
    let mut next = history.clone();
    if !plan.evidence.no_op {
        apply_patch_with_history(&mut candidate, &plan.patch, &mut next, "Edit sketch")?;
    }
    let result = FeatureEditResult {
        tree: feature_tree(&candidate)?,
        history: DocumentHistoryState::new(next.clone()),
        evidence: plan.evidence,
    };
    *doc = candidate;
    *history = next;
    Ok(result)
}
pub fn plan_document_sketch_edit(path: &str, edit: &SketchEdit) -> Result<SketchEditPlan> {
    let doc = read_ocad(path)?;
    let mut plan =
        plan_sketch_edit_with_kernel(&doc, edit, &opencad_kernel_occt::OcctGeometryKernel::new())?;
    if !plan.evidence.no_op {
        let mut candidate = doc;
        opencad_file::apply_patch_to_document(&mut candidate, &plan.patch)?;
        plan.evidence = verify_editor_document_native(&candidate)?;
    }
    Ok(plan)
}
pub fn apply_document_sketch_edit(
    path: &str,
    edit: &SketchEdit,
    history: Option<DocumentHistory>,
) -> Result<FeatureEditResult> {
    let mut doc = read_ocad(path)?;
    let before = feature_tree(&doc)?.revision;
    let result = apply_sketch_edit_with_kernel(
        &mut doc,
        edit,
        &mut history.unwrap_or_default(),
        &opencad_kernel_occt::OcctGeometryKernel::new(),
    )?;
    if !result.evidence.no_op {
        verify_editor_document_native(&doc)?;
    }
    let current = read_ocad(path)?;
    if current.metadata.id != doc.metadata.id || feature_tree(&current)?.revision != before {
        return Err(OpenCadError::validation(
            "document changed during sketch verification",
        ));
    }
    if !result.evidence.no_op {
        write_ocad(path, &doc)?;
    }
    Ok(result)
}
