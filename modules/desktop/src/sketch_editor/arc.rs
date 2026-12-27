//! ADR-104: constant three-click intent expands to existing exact source.
//! ADR-143: an arc may store no angles and follow its ends.
//! ADR-127: either end may be an existing point instead of a new one.
use super::*;
use opencad_geometry::{ProfileSegment, SolvedSketch, POSITION_TOLERANCE_M, ROTATION_TOLERANCE};
use opencad_sketch::ArcEntity;
use std::f64::consts::TAU;

fn constant(doc: &OcadDocument, text: &str) -> Result<(Coord, f64)> {
    if !opencad_graph::parameter_names_in_expr(text).is_empty() {
        return Err(OpenCadError::validation(
            "arc creation requires constant unit-bearing coordinates; associative parameter input is not admitted",
        ));
    }
    Ok((
        coord(doc, text, false)?,
        opencad_graph::eval_length_expr_strict(text, &Default::default())?,
    ))
}
/// Largest distance (m) of an existing end point from the arc's circle.
const ON_ARC_TOLERANCE_M: f64 = 1e-7;

/// Solved position of an existing point that curves may share.
fn existing(doc: &OcadDocument, sketch: &Sketch, id: &str) -> Result<[f64; 2]> {
    if !point_constraint_allowed(sketch, id) {
        return Err(OpenCadError::validation(format!(
            "arc end '{id}' is not an existing ordinary point of this sketch"
        )));
    }
    let values = opencad_graph::evaluate_param_graph_strict(&doc.parameters)?;
    let solved = opencad_feature::param_apply::solved_sketch_copy(sketch, &values)?;
    match solved.find_entity(id) {
        Some(SketchEntity::Point(PointEntity {
            x: Coord::Literal(x),
            y: Coord::Literal(y),
            ..
        })) => Ok([*x, *y]),
        _ => Err(OpenCadError::validation(format!(
            "arc end '{id}' has no solved position"
        ))),
    }
}
/// Position of one end, with its source coordinates when the point is new.
type End = ([f64; 2], Option<[Coord; 2]>);
fn end(doc: &OcadDocument, sketch: &Sketch, point: Option<&str>, [x, y]: [&str; 2]) -> Result<End> {
    match point {
        Some(id) if x.is_empty() && y.is_empty() => Ok((existing(doc, sketch, id)?, None)),
        Some(_) => Err(OpenCadError::validation(
            "give an arc end either an existing point or coordinates, not both",
        )),
        None => {
            let (x_source, x) = constant(doc, x)?;
            let (y_source, y) = constant(doc, y)?;
            Ok(([x, y], Some([x_source, y_source])))
        }
    }
}
fn length(value: f64) -> Result<Coord> {
    Coord::expr(format!("{:.12} mm", value * 1000.))
}

pub(super) fn entities(
    doc: &OcadDocument,
    sketch: &Sketch,
    form: &SketchForm,
) -> Result<Vec<SketchEntity>> {
    let SketchForm::Arc {
        id,
        center_x,
        center_y,
        start_x,
        start_y,
        start_point,
        end_direction_x,
        end_direction_y,
        end_point,
        follow_ends,
        clockwise,
        close_sector,
        construction,
    } = form
    else {
        return Err(OpenCadError::validation("expected arc creation intent"));
    };
    base(id, false)?;
    if sketch.find_entity(id).is_some() {
        return Err(OpenCadError::validation("arc source ID already exists"));
    }
    let (cx_source, cx) = constant(doc, center_x)?;
    let (cy_source, cy) = constant(doc, center_y)?;
    let ([sx, sy], new_start) = end(doc, sketch, start_point.as_deref(), [start_x, start_y])?;
    let ([dx, dy], new_end) = end(
        doc,
        sketch,
        end_point.as_deref(),
        [end_direction_x, end_direction_y],
    )?;
    let r = (sx - cx).hypot(sy - cy);
    if (dx - cx).hypot(dy - cy) <= POSITION_TOLERANCE_M {
        return Err(OpenCadError::validation(
            "arc end direction must differ from centre above 1 nm",
        ));
    }
    let off = (dx - cx).hypot(dy - cy) - r;
    if end_point.is_some() && (off.is_nan() || off.abs() > ON_ARC_TOLERANCE_M) {
        return Err(OpenCadError::validation(format!(
            "the chosen end point is {:.6} mm away from the arc; move the centre so that both ends are equally far from it, or end the arc beside the point",
            off.abs() * 1000.
        )));
    }
    let a = (sy - cy).atan2(sx - cx).rem_euclid(TAU);
    let b = (dy - cy).atan2(dx - cx).rem_euclid(TAU);
    let sweep = if *clockwise {
        (a - b).rem_euclid(TAU)
    } else {
        (b - a).rem_euclid(TAU)
    };
    if !sweep.is_finite() || sweep <= ROTATION_TOLERANCE || sweep >= TAU - ROTATION_TOLERANCE {
        return Err(OpenCadError::validation(
            "arc requires an unambiguous positive sub-full-turn sweep",
        ));
    }
    let canonical_start = if *clockwise { b } else { a };
    let canonical_end = canonical_start + sweep;
    let center = [cx, cy];
    let clicked_start = [sx, sy];
    let projected_end = [cx + r * b.cos(), cy + r * b.sin()];
    let (start, end) = if *clockwise {
        (projected_end, clicked_start)
    } else {
        (clicked_start, projected_end)
    };
    let mid = canonical_start + sweep / 2.;
    // This transient fan validates the existing portable subset, even for an
    // open draft. Its radial lines are persisted only when closure was requested.
    opencad_geometry::validate_arc_sector_profile(&SolvedSketch {
        profile_ref: "editor arc admission".into(),
        points: Vec::new(),
        closed: true,
        circle: None,
        ellipse: None,
        cubic_bezier: None,
        placement: None,
        segments: vec![
            ProfileSegment::Arc {
                start_m: start,
                mid_m: [cx + r * mid.cos(), cy + r * mid.sin()],
                end_m: end,
            },
            ProfileSegment::Line {
                start_m: end,
                end_m: center,
            },
            ProfileSegment::Line {
                start_m: center,
                end_m: start,
            },
        ],
    })?;
    let center_id = EntityId::new(format!("{id}_center"))?;
    let end_id = |point: &Option<String>, suffix: &str| match point {
        Some(point) => EntityId::new(point),
        None => EntityId::new(format!("{id}_{suffix}")),
    };
    let start_id = end_id(start_point, "start")?;
    let end_id = end_id(end_point, "end")?;
    let (arc_start, arc_end) = if *clockwise {
        (end_id.clone(), start_id.clone())
    } else {
        (start_id.clone(), end_id.clone())
    };
    let mut result = vec![SketchEntity::Point(PointEntity {
        base: base(center_id.as_str(), false)?,
        x: cx_source,
        y: cy_source,
    })];
    if let Some([x, y]) = new_start {
        result.push(SketchEntity::Point(PointEntity {
            base: base(start_id.as_str(), false)?,
            x,
            y,
        }));
    }
    if new_end.is_some() {
        result.push(SketchEntity::Point(PointEntity {
            base: base(end_id.as_str(), false)?,
            x: length(projected_end[0])?,
            y: length(projected_end[1])?,
        }));
    }
    let angle = |value: f64| -> Result<Option<Coord>> {
        if *follow_ends {
            return Ok(None);
        }
        Coord::expr(format!("{value:.17} rad")).map(Some)
    };
    result.push(SketchEntity::Arc(ArcEntity {
        base: base(id, *construction)?,
        center: center_id.clone(),
        radius: length(r)?,
        start_angle: angle(canonical_start)?,
        end_angle: angle(canonical_end)?,
        start_point: Some(arc_start.clone()),
        end_point: Some(arc_end.clone()),
        resolved_angles_rad: None,
    }));
    if *close_sector {
        for (suffix, start, end) in [
            ("start_ray", center_id.clone(), arc_start),
            ("end_ray", arc_end, center_id),
        ] {
            result.push(SketchEntity::Line(LineEntity {
                base: base(&format!("{id}_{suffix}"), *construction)?,
                start,
                end,
            }));
        }
    }
    Ok(result)
}
