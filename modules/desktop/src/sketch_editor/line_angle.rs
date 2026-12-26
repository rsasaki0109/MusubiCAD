//! ADR-137: the angle seen between two lines, as a directed angle constraint.
use super::*;
use opencad_feature::param_apply::solved_sketch_copy;
use std::f64::consts::{PI, TAU};

/// Ends closer than this (m) meet in a corner.
const CORNER_TOLERANCE_M: f64 = 1e-7;
/// Largest difference (rad) between the wanted and the solved angle.
const ANGLE_TOLERANCE_RAD: f64 = 1e-6;

type Segment = [[f64; 2]; 2];

fn segment(sketch: &Sketch, id: &str) -> Result<Segment> {
    let at = |id: &EntityId| match sketch.find_entity(id.as_str()) {
        Some(SketchEntity::Point(PointEntity {
            x: Coord::Literal(x),
            y: Coord::Literal(y),
            ..
        })) => Some([*x, *y]),
        _ => None,
    };
    match sketch.find_entity(id) {
        Some(SketchEntity::Line(line)) => at(&line.start).zip(at(&line.end)).map(Into::into),
        _ => None,
    }
    .ok_or_else(|| OpenCadError::validation(format!("an angle needs two drawn lines, not '{id}'")))
}

/// Angle (rad) from the first to the second segment, counterclockwise.
fn directed(a: Segment, b: Segment) -> f64 {
    let heading = |s: Segment| (s[1][1] - s[0][1]).atan2(s[1][0] - s[0][0]);
    (heading(b) - heading(a)).rem_euclid(TAU)
}

/// A constraint that keeps `expr` between lines `a` and `b`: in the corner where
/// they meet, or else at the crossing side whose angle is nearest to it now.
pub(super) fn constraint(
    doc: &OcadDocument,
    sketch_id: &str,
    id: &str,
    [a, b]: [&str; 2],
    expr: &str,
) -> Result<Constraint> {
    if a == b {
        return Err(OpenCadError::validation(
            "constraint requires two different lines",
        ));
    }
    coord(doc, expr, true)?;
    let expr = expr.trim();
    if expr.contains(['+', '-']) {
        return Err(OpenCadError::validation(
            "enter the angle as one value or parameter, without + or -",
        ));
    }
    let values = opencad_graph::evaluate_param_graph_strict(&doc.parameters)?;
    let wanted = opencad_graph::eval_angle_expr_strict(expr, &values)?;
    if !(ANGLE_TOLERANCE_RAD..=PI - ANGLE_TOLERANCE_RAD).contains(&wanted) {
        return Err(OpenCadError::validation(
            "the angle must be between 0 deg and 180 deg",
        ));
    }
    let solved = solved_sketch_copy(authored(doc, sketch_id)?, &values)?;
    let (first, second) = (segment(&solved, a)?, segment(&solved, b)?);
    let near = |p: [f64; 2], q: [f64; 2]| (p[0] - q[0]).hypot(p[1] - q[1]) <= CORNER_TOLERANCE_M;
    let turn = directed(first, second);
    // Whether both lines run away from (or towards) the corner.
    let alike = if near(first[0], second[0]) || near(first[1], second[1]) {
        true
    } else if near(first[0], second[1]) || near(first[1], second[0]) {
        false
    } else {
        let between = turn.min(TAU - turn);
        (between - wanted).abs() <= (PI - between - wanted).abs()
    };
    let line = |id: &str| EntityId::new(id);
    // The order in which the turn is to the left, so that it stays below 180 deg.
    let (line_a, line_b) = if turn <= PI {
        (line(a)?, line(b)?)
    } else {
        (line(b)?, line(a)?)
    };
    Ok(Constraint::Angle {
        id: ConstraintId::new(id)?,
        line_a,
        line_b,
        expr: Expression::new(if alike {
            expr.to_string()
        } else {
            format!("180 deg - {expr}")
        })?,
    })
}

/// The solver accepts a line turned by half a turn; such a result is refused.
pub(super) fn verify(doc: &OcadDocument, sketch: &Sketch, id: &str) -> Result<()> {
    let values = opencad_graph::evaluate_param_graph_strict(&doc.parameters)?;
    let found = sketch.constraints.iter().find(|c| c.id().as_str() == id);
    let Some(Constraint::Angle {
        line_a,
        line_b,
        expr,
        ..
    }) = found
    else {
        return Err(OpenCadError::validation("the angle constraint is missing"));
    };
    let solved = solved_sketch_copy(sketch, &values)?;
    let turn = directed(
        segment(&solved, line_a.as_str())?,
        segment(&solved, line_b.as_str())?,
    );
    let wanted = opencad_graph::eval_angle_expr_strict(expr.as_str(), &values)?;
    let off = (turn - wanted).rem_euclid(TAU);
    if off.min(TAU - off) > ANGLE_TOLERANCE_RAD {
        return Err(OpenCadError::validation(
            "this angle is too far from the drawn one and would turn a line around; draw the lines closer to it, or set an angle in between first",
        ));
    }
    Ok(())
}
