//! ADR-141: closed outlines that cross themselves.

use std::f64::consts::TAU;

use opencad_core::Result;

use crate::collapse::position;
use crate::curve_edit::{crossings, EditCurve};
use crate::entity::{Coord, SketchEntity};
use crate::profile::detect_profiles;
use crate::solve::arc_angles;
use crate::Sketch;

/// The first two lines or arcs of a closed outline that cross each other, in a
/// solved sketch.  Touching without crossing is not reported.
pub fn crossed_outline(sketch: &Sketch) -> Result<Option<String>> {
    for profile in detect_profiles(&sketch.entities)? {
        if !profile.is_closed() || profile.entity_ids.len() < 2 {
            continue;
        }
        let mut curves = Vec::new();
        for id in &profile.entity_ids {
            if let Some(curve) = curve(sketch, id.as_str())? {
                curves.push((id, curve));
            }
        }
        for (i, (a, first)) in curves.iter().enumerate() {
            for (b, second) in &curves[i + 1..] {
                if !crossings(*first, *second).is_empty() {
                    return Ok(Some(format!("'{a}' and '{b}' cross each other")));
                }
            }
        }
    }
    Ok(None)
}

fn curve(sketch: &Sketch, id: &str) -> Result<Option<EditCurve>> {
    Ok(match sketch.find_entity(id) {
        Some(SketchEntity::Line(line)) => position(sketch, line.start.as_str())
            .zip(position(sketch, line.end.as_str()))
            .map(|(start_m, end_m)| EditCurve::Line { start_m, end_m }),
        Some(SketchEntity::Arc(arc)) => {
            let (start_rad, end_rad) = arc_angles(sketch, arc)?;
            match (position(sketch, arc.center.as_str()), &arc.radius) {
                (Some(center_m), Coord::Literal(radius_m)) => Some(EditCurve::Arc {
                    center_m,
                    radius_m: *radius_m,
                    start_rad,
                    sweep_rad: (end_rad - start_rad).rem_euclid(TAU),
                }),
                _ => None,
            }
        }
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workplane::Workplane;
    use serde_json::{json, Value};
    use std::f64::consts::PI;

    fn point(id: &str, x: f64, y: f64) -> Value {
        json!({"type": "point", "id": id, "construction": false, "x": x, "y": y})
    }
    fn line(id: &str, start: &str, end: &str) -> Value {
        json!({"type": "line", "id": id, "construction": false, "start": start, "end": end})
    }
    fn arc(id: &str, center: &str, radius: f64, angles: [f64; 2], ends: [&str; 2]) -> Value {
        json!({"type": "arc", "id": id, "construction": false, "center": center, "radius": radius,
            "start_angle": angles[0], "end_angle": angles[1], "start_point": ends[0], "end_point": ends[1]})
    }
    fn found(entities: Vec<Value>) -> Option<String> {
        let id = opencad_core::SketchId::new("sketch:s").unwrap();
        let mut sketch = Sketch::new(id, "S", Workplane::xy());
        for entity in entities {
            sketch
                .add_entity(serde_json::from_value(entity).unwrap())
                .unwrap();
        }
        crossed_outline(&sketch).unwrap()
    }
    fn polygon(corners: &[[f64; 2]]) -> Vec<Value> {
        let n = corners.len();
        (0..n)
            .flat_map(|i| {
                let [x, y] = corners[i];
                let ends = [format!("ent:p{i}"), format!("ent:p{}", (i + 1) % n)];
                let side = line(&format!("ent:l{i}"), &ends[0], &ends[1]);
                [point(&ends[0], x, y), side]
            })
            .collect()
    }

    #[test]
    fn lines_that_cross_are_named_and_touching_ones_are_not() {
        let bow = polygon(&[[0., 0.], [0.04, 0.03], [0.04, 0.], [0., 0.03]]);
        let expected = "'ent:l0' and 'ent:l2' cross each other";
        assert_eq!(found(bow).as_deref(), Some(expected));
        // The tip of a notch rests on the opposite side.
        let notch = [[0., 0.], [0.04, 0.], [0.04, 0.03], [0.02, 0.], [0., 0.03]];
        assert_eq!(found(polygon(&notch)), None);
    }

    #[test]
    fn arcs_may_meet_their_neighbours_but_not_cross_a_side() {
        // A slot whose lines miss the tangent by less than the solver tolerance.
        for off in [0., 1e-9, -1e-9] {
            let slot = vec![
                point("ent:a", 0., -0.01),
                point("ent:b", 0.04, -0.01 + off),
                point("ent:c", 0.04, 0.01),
                point("ent:d", 0., 0.01 + off),
                point("ent:m", 0.04, 0.),
                point("ent:n", 0., 0.),
                line("ent:low", "ent:a", "ent:b"),
                line("ent:high", "ent:c", "ent:d"),
                arc(
                    "ent:right",
                    "ent:m",
                    0.01,
                    [-PI / 2., PI / 2.],
                    ["ent:b", "ent:c"],
                ),
                arc(
                    "ent:left",
                    "ent:n",
                    0.01,
                    [PI / 2., 1.5 * PI],
                    ["ent:d", "ent:a"],
                ),
            ];
            assert_eq!(found(slot), None);
        }
        // A hollow top of 20 mm radius, 10 mm or 30 mm above the base.
        for (height, crossed) in [(0.01, true), (0.03, false)] {
            let hollow = vec![
                point("ent:a", 0., 0.),
                point("ent:b", 0.04, 0.),
                point("ent:c", 0.04, height),
                point("ent:d", 0., height),
                point("ent:m", 0.02, height),
                line("ent:base", "ent:a", "ent:b"),
                line("ent:right", "ent:b", "ent:c"),
                line("ent:left", "ent:d", "ent:a"),
                arc("ent:top", "ent:m", 0.02, [PI, 2. * PI], ["ent:d", "ent:c"]),
            ];
            let expected = crossed.then(|| "'ent:base' and 'ent:top' cross each other".to_string());
            assert_eq!(found(hollow), expected);
        }
    }

    #[test]
    fn arcs_that_cross_each_other_are_found() {
        // Two arcs of 10 mm on centres 16 mm apart, joined below by a line.
        let y = 0.;
        let entities = vec![
            point("ent:a", -0.018, y),
            point("ent:b", 0.002, y),
            point("ent:c", -0.002, y),
            point("ent:d", 0.018, y),
            point("ent:m", -0.008, y),
            point("ent:n", 0.008, y),
            arc("ent:first", "ent:m", 0.01, [0., PI], ["ent:b", "ent:a"]),
            arc("ent:second", "ent:n", 0.01, [0., PI], ["ent:d", "ent:c"]),
            point("ent:e", 0., -0.01),
            line("ent:be", "ent:b", "ent:e"),
            line("ent:ec", "ent:e", "ent:c"),
            point("ent:f", 0., -0.03),
            line("ent:af", "ent:a", "ent:f"),
            line("ent:fd", "ent:f", "ent:d"),
        ];
        let expected = "'ent:first' and 'ent:second' cross each other";
        assert_eq!(found(entities).as_deref(), Some(expected));
    }
}
