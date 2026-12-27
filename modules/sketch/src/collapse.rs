//! ADR-140: outlines that satisfy their constraints only by collapsing.

use opencad_core::Result;
use opencad_solver::{solve_with_diagnostics, SolverOptions, DEFAULT_RESIDUAL_TOLERANCE};

use crate::entity::{Coord, SketchEntity};
use crate::profile::detect_profiles;
use crate::solve::{apply_solution, problem_with_start};
use crate::Sketch;

/// Residual tolerance (m or rad) of the second, sharper solve.
const SHARP_TOLERANCE: f64 = 1e-13;
/// The usual damping of 1e-4 would hold a nearly flat outline where it is.
const SHARP_DAMPING: f64 = 1e-12;
/// Each iteration about halves what a flat outline has left.
const SHARP_ITERATIONS: usize = 60;
/// A size that the sharper solve reduces this many times was only rounding.
const SHRINK_FACTOR: f64 = 10.0;

/// Something that may have collapsed, with its size and its extent (m).
struct Part {
    name: String,
    size: f64,
    extent: f64,
}

/// What collapsed in a solved sketch, whose sizes must already be resolved to
/// literals: a line without length or an outline of lines without width.
///
/// Where two constraints only just meet, a residual of `t` leaves a width of about
/// `sqrt(t * extent)`: micrometres for a part of some centimetres.  That can also be
/// a real thin shape, so narrow parts are solved again more sharply.  A real one
/// keeps its size.
pub fn collapsed_outline(sketch: &Sketch) -> Result<Option<String>> {
    let suspects = parts(sketch)?;
    let narrow = |part: &Part| part.size <= 2.0 * (DEFAULT_RESIDUAL_TOLERANCE * part.extent).sqrt();
    if !suspects.iter().any(narrow) {
        return Ok(None);
    }
    let (equations, registry, start) = problem_with_start(sketch)?;
    let mut sharp = sketch.clone();
    if !equations.is_empty() {
        let options = SolverOptions {
            tolerance: SHARP_TOLERANCE,
            max_iterations: SHARP_ITERATIONS,
            damping: SHARP_DAMPING,
            ..SolverOptions::default()
        };
        // The best coordinates count, also when rounding ends the solve early.
        let (output, _) = solve_with_diagnostics(&equations, start, &options);
        apply_solution(&mut sharp, &registry, &output.vars)?;
    }
    let found = suspects.iter().zip(parts(&sharp)?).find(|(before, after)| {
        narrow(before) && after.size <= DEFAULT_RESIDUAL_TOLERANCE.max(before.size / SHRINK_FACTOR)
    });
    Ok(found.map(|(before, _)| before.name.clone()))
}

fn parts(sketch: &Sketch) -> Result<Vec<Part>> {
    let extent = |points: &[[f64; 2]]| -> (f64, [f64; 2]) {
        let mut longest = (0.0, [0.0; 2]);
        for (i, a) in points.iter().enumerate() {
            for b in &points[i + 1..] {
                let along = [b[0] - a[0], b[1] - a[1]];
                let length = along[0].hypot(along[1]);
                if length > longest.0 {
                    longest = (length, along);
                }
            }
        }
        longest
    };
    let ends = |id: &str| match sketch.find_entity(id) {
        Some(SketchEntity::Line(line)) => Some([
            position(sketch, line.start.as_str())?,
            position(sketch, line.end.as_str())?,
        ]),
        _ => None,
    };
    let mut found = Vec::new();
    for profile in detect_profiles(&sketch.entities)? {
        let lines: Vec<_> = profile
            .entity_ids
            .iter()
            .map(|id| ends(id.as_str()))
            .collect();
        let points: Vec<[f64; 2]> = lines.iter().flatten().flatten().copied().collect();
        let (length, along) = extent(&points);
        for (id, line) in profile.entity_ids.iter().zip(&lines) {
            if let Some([a, b]) = line {
                found.push(Part {
                    name: format!("line '{id}' has no length"),
                    size: (b[0] - a[0]).hypot(b[1] - a[1]),
                    extent: length,
                });
            }
        }
        // Arcs and curves give an outline width of their own.
        if profile.is_closed() && !lines.is_empty() && lines.iter().all(Option::is_some) {
            let across = |p: &[f64; 2]| (along[0] * p[1] - along[1] * p[0]) / length;
            let (low, high) = points
                .iter()
                .map(across)
                .fold((f64::INFINITY, f64::NEG_INFINITY), |(low, high), at| {
                    (low.min(at), high.max(at))
                });
            found.push(Part {
                name: "its outline is flat".into(),
                size: if length > 0.0 { high - low } else { 0.0 },
                extent: length,
            });
        }
    }
    Ok(found)
}

pub(crate) fn position(sketch: &Sketch, id: &str) -> Option<[f64; 2]> {
    match sketch.find_entity(id) {
        Some(SketchEntity::Point(point)) => match (&point.x, &point.y) {
            (Coord::Literal(x), Coord::Literal(y)) => Some([*x, *y]),
            _ => None,
        },
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workplane::Workplane;
    use crate::{solve_sketch, Constraint};
    use serde_json::json;

    /// A four-sided outline through the given corners (m).
    fn outline(corners: [[f64; 2]; 4], constraints: serde_json::Value) -> Sketch {
        let id = opencad_core::SketchId::new("sketch:s").unwrap();
        let mut sketch = Sketch::new(id, "S", Workplane::xy());
        for (n, [x, y]) in corners.iter().enumerate() {
            let point = json!({"type": "point", "id": format!("ent:p{n}"), "construction": false, "x": x, "y": y});
            let line = json!({"type": "line", "id": format!("ent:l{n}"), "construction": false,
                "start": format!("ent:p{n}"), "end": format!("ent:p{}", (n + 1) % 4)});
            for entity in [point, line] {
                sketch
                    .add_entity(serde_json::from_value(entity).unwrap())
                    .unwrap();
            }
        }
        let constraints: Vec<Constraint> = serde_json::from_value(constraints).unwrap();
        for constraint in constraints {
            sketch.add_constraint(constraint).unwrap();
        }
        sketch
    }

    const SQUARE: [[f64; 2]; 4] = [[0., 0.], [0.04, 0.], [0.04, 0.03], [0., 0.03]];

    #[test]
    fn a_solve_that_removes_a_line_or_the_width_is_named() {
        let mut sound = outline(
            SQUARE,
            json!([{"type": "horizontal", "id": "con:h", "line": "ent:l0"}]),
        );
        solve_sketch(&mut sound, &SolverOptions::default()).unwrap();
        assert_eq!(collapsed_outline(&sound).unwrap(), None);

        // The corner p2 moves onto the level line l0, but p1 to p2 is upright.
        let mut gone = outline(
            SQUARE,
            json!([
                {"type": "horizontal", "id": "con:h", "line": "ent:l0"},
                {"type": "vertical", "id": "con:v", "line": "ent:l1"},
                {"type": "point_on_line", "id": "con:on", "point": "ent:p2", "line": "ent:l0"},
            ]),
        );
        solve_sketch(&mut gone, &SolverOptions::default()).unwrap();
        let found = collapsed_outline(&gone).unwrap().unwrap();
        assert_eq!(found, "line 'ent:l1' has no length");
    }

    #[test]
    fn construction_lines_and_open_lines_may_be_flat() {
        let flat = [[0., 0.], [0.02, 0.], [0.04, 0.], [0.06, 0.]];
        assert_eq!(
            collapsed_outline(&outline(flat, json!([])))
                .unwrap()
                .unwrap(),
            "its outline is flat"
        );
        let mut open = outline(flat, json!([]));
        open.entities.retain(|e| e.id().as_str() != "ent:l3");
        assert_eq!(collapsed_outline(&open).unwrap(), None);
    }
}
