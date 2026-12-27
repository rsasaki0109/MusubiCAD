//! ADR-144: let an arc with stored angles turn with the lines at its ends.
use super::round_corner::{dof, names_parameter, position, HELD_TOLERANCE_M};
use super::*;
use opencad_feature::param_apply::solved_sketch_copy;
use opencad_sketch::ArcEntity;

/// Largest cosine of the angle between a line and the radius at its end that still
/// counts as a smooth join.
const SMOOTH_COSINE: f64 = 1e-6;

/// Why the angles of `arc` cannot be left out, if so.
fn refusal(arc: &ArcEntity) -> Option<&'static str> {
    let (Some(start), Some(end)) = (&arc.start_angle, &arc.end_angle) else {
        return Some("already turns with its ends");
    };
    if names_parameter(start) || names_parameter(end) {
        return Some("follows a parameter through its angles; change those angles instead");
    }
    match (&arc.start_point, &arc.end_point) {
        (Some(start), Some(end)) if start != end => None,
        _ => Some("needs two different end points"),
    }
}

pub(super) fn targets(sketch: &Sketch) -> Vec<String> {
    let arcs = sketch.entities.iter().filter_map(|entity| match entity {
        SketchEntity::Arc(arc) if refusal(arc).is_none() => Some(arc.base.id.as_str().into()),
        _ => None,
    });
    arcs.collect()
}

/// Radius (m) of a solved circle or arc.
fn radius(entity: &SketchEntity) -> Option<f64> {
    match entity {
        SketchEntity::Circle(circle) => Some(&circle.radius),
        SketchEntity::Arc(arc) => Some(&arc.radius),
        _ => None,
    }
    .and_then(|radius| match radius {
        Coord::Literal(value) => Some(*value),
        Coord::Expr(_) => None,
    })
}

/// Lines that end where `arc` does and continue it smoothly, without a constraint for it.
fn smooth_lines(source: &Sketch, solved: &Sketch, arc: &ArcEntity) -> Result<Vec<EntityId>> {
    let center = position(solved, arc.center.as_str())?;
    let mut found = Vec::new();
    for end in [&arc.start_point, &arc.end_point].into_iter().flatten() {
        let at = position(solved, end.as_str())?;
        for entity in &source.entities {
            let SketchEntity::Line(line) = entity else {
                continue;
            };
            let far = match (line.start == *end, line.end == *end) {
                (true, false) => &line.end,
                (false, true) => &line.start,
                _ => continue,
            };
            let held = source.constraints.iter().any(|c| {
                matches!(c, Constraint::Tangent { line: l, curve, .. } if *l == line.base.id && *curve == arc.base.id)
            });
            let far = position(solved, far.as_str())?;
            let along = [far[0] - at[0], far[1] - at[1]];
            let out = [at[0] - center[0], at[1] - center[1]];
            let sizes = along[0].hypot(along[1]) * out[0].hypot(out[1]);
            let cosine = (along[0] * out[0] + along[1] * out[1]).abs() / sizes;
            if !held && cosine <= SMOOTH_COSINE {
                found.push(line.base.id.clone());
            }
        }
    }
    Ok(found)
}

pub(super) fn patch(doc: &OcadDocument, edit: &SketchEdit) -> Result<DesignPatch> {
    let [SketchForm::ReleaseArc { id }] = edit.operations.as_slice() else {
        return Err(OpenCadError::validation(
            "release_arc must be the sole sketch form operation",
        ));
    };
    let sketch = authored(doc, &edit.sketch_id)?;
    let Some(SketchEntity::Arc(arc)) = sketch.find_entity(id) else {
        return Err(OpenCadError::validation(format!("'{id}' is not an arc")));
    };
    if let Some(reason) = refusal(arc) {
        return Err(OpenCadError::validation(format!("arc '{id}' {reason}")));
    }
    let values = opencad_graph::evaluate_param_graph_strict(&doc.parameters)?;
    let solved = solved_sketch_copy(sketch, &values)?;
    let length = |v: f64| Coord::expr(format!("{:.12} mm", v * 1000.));
    let mut ops = Vec::new();
    // The arc loses what held its shape. Store everything where it is now, so that the
    // solver has nothing to move. Lengths that name parameters stay as they are.
    for entity in &sketch.entities {
        let now = solved.find_entity(entity.id().as_str());
        let mut next = entity.clone();
        match &mut next {
            SketchEntity::Point(point)
                if point_constraint_allowed(sketch, entity.id().as_str()) =>
            {
                let at = position(&solved, entity.id().as_str())?;
                for (coord, at) in [&mut point.x, &mut point.y].into_iter().zip(at) {
                    let stored = opencad_sketch::solve::coord_value(coord).ok();
                    if stored.is_some_and(|stored| (stored - at).abs() > 1e-12) {
                        *coord = length(at)?;
                    }
                }
            }
            SketchEntity::Circle(CircleEntity { radius: coord, .. })
            | SketchEntity::Arc(ArcEntity { radius: coord, .. }) => {
                let stored = opencad_sketch::solve::coord_value(coord).ok();
                if let (Some(stored), Some(now)) = (stored, now.and_then(radius)) {
                    if (stored - now).abs() > 1e-12 {
                        *coord = length(now)?;
                    }
                }
            }
            _ => {}
        }
        if let SketchEntity::Arc(next) = &mut next {
            if next.base.id == arc.base.id {
                (next.start_angle, next.end_angle) = (None, None);
            }
        }
        if next != *entity {
            ops.push(PatchOperation::ReplaceSketchEntity {
                sketch_id: edit.sketch_id.clone(),
                entity: next,
            });
        }
    }
    let solve = |ops: &[PatchOperation]| -> Result<Sketch> {
        let mut candidate = doc.clone();
        opencad_file::apply_patch_to_document(&mut candidate, &DesignPatch::new(ops.to_vec()))?;
        solved_sketch_copy(authored(&candidate, &edit.sketch_id)?, &values)
    };
    let mut result = solve(&ops)?;
    // Keep the joins that are smooth now, unless something else already does.
    let name = id.strip_prefix("ent:").unwrap_or(id);
    let mut number = 0;
    for line in smooth_lines(sketch, &solved, arc)? {
        let constraint = loop {
            number += 1;
            let free = format!("con:{name}_smooth_{number}");
            if !sketch.constraints.iter().any(|c| c.id().as_str() == free) {
                break ConstraintId::new(free)?;
            }
        };
        let mut tried = ops.clone();
        tried.push(PatchOperation::AddSketchConstraint {
            sketch_id: edit.sketch_id.clone(),
            constraint: Constraint::Tangent {
                id: constraint,
                line,
                curve: arc.base.id.clone(),
            },
        });
        if let Ok(next) = solve(&tried) {
            if dof(&next) < dof(&result) {
                (ops, result) = (tried, next);
            }
        }
    }
    for entity in &solved.entities {
        let id = entity.id().as_str();
        let moved = if matches!(entity, SketchEntity::Point(_)) {
            let (was, now) = (position(&solved, id)?, position(&result, id)?);
            (now[0] - was[0]).hypot(now[1] - was[1])
        } else {
            let now = result.find_entity(id).and_then(radius);
            radius(entity).zip(now).map_or(0., |(a, b)| (a - b).abs())
        };
        if moved.is_nan() || moved > HELD_TOLERANCE_M {
            return Err(OpenCadError::validation(format!(
                "letting this arc turn would move '{id}' by {:.6} mm; add dimensions until the sketch is fully constrained first",
                moved * 1000.
            )));
        }
    }
    DesignPatch::new(ops).with_revision_precondition(&document_design_state(doc))
}
