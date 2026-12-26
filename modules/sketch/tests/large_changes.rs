//! ADR-135: sizes far from the current ones are reached in steps.
use opencad_core::{EntityId, SketchId};
use opencad_sketch::solve::solve_sketch;
use opencad_sketch::{Coord, GlobalPlane, Sketch, SketchEntity, Workplane};
use opencad_solver::{SolveStatus, SolverOptions};
use serde_json::{json, Value};

/// A 40 mm wide parallelogram with 10 mm shear and 30 mm height, whose width
/// and diagonal are changed to those of a parallelogram `width_m` wide.
fn parallelogram(width_m: f64, extra: Option<Value>) -> Sketch {
    let id = SketchId::new("sketch:parallelogram").unwrap();
    let plane = Workplane::Global {
        plane: GlobalPlane::XY,
    };
    let mut sketch = Sketch::new(id, "Parallelogram", plane);
    let point = |id: &str, x: f64, y: f64| json!({"type": "point", "id": id, "x": x, "y": y});
    let line = |id: &str, a: &str, b: &str| json!({"type": "line", "id": id, "start": a, "end": b});
    sketch.entities = serde_json::from_value(json!([
        point("ent:a", 0., 0.),
        point("ent:b", 0.04, 0.),
        point("ent:c", 0.05, 0.03),
        point("ent:d", 0.01, 0.03),
        line("ent:ab", "ent:a", "ent:b"),
        line("ent:bc", "ent:b", "ent:c"),
        line("ent:cd", "ent:c", "ent:d"),
        line("ent:da", "ent:d", "ent:a"),
    ]))
    .unwrap();
    let length = |id: &str, a: &str, b: &str, value: f64| json!({"type": "distance", "id": id, "target": {"a": a, "b": b}, "expr": format!("{value} m")});
    let mut constraints = vec![
        json!({"type": "horizontal", "id": "con:level", "line": "ent:ab"}),
        json!({"type": "parallel", "id": "con:p1", "line_a": "ent:ab", "line_b": "ent:cd"}),
        json!({"type": "parallel", "id": "con:p2", "line_a": "ent:bc", "line_b": "ent:da"}),
        length("con:width", "ent:a", "ent:b", width_m),
        length("con:side", "ent:b", "ent:c", 0.01_f64.hypot(0.03)),
        length(
            "con:diagonal",
            "ent:a",
            "ent:c",
            (width_m + 0.01).hypot(0.03),
        ),
    ];
    constraints.extend(extra);
    sketch.constraints = serde_json::from_value(json!(constraints)).unwrap();
    sketch
}

fn at(sketch: &Sketch, id: &str) -> [f64; 2] {
    let id = EntityId::new(id).unwrap();
    match sketch.find_entity(id.as_str()) {
        Some(SketchEntity::Point(p)) => match (&p.x, &p.y) {
            (Coord::Literal(x), Coord::Literal(y)) => [*x, *y],
            other => panic!("{other:?}"),
        },
        other => panic!("{other:?}"),
    }
}

#[test]
fn far_sizes_are_reached_on_the_same_side() {
    // 0.4 mm and 400 mm failed before; the others are checked for no change.
    for width in [0.0004, 0.004, 0.02, 0.08, 0.4] {
        let mut sketch = parallelogram(width, None);
        let status = solve_sketch(&mut sketch, &SolverOptions::default()).unwrap();
        assert!(
            matches!(status, SolveStatus::Solved { .. }),
            "{width}: {status:?}"
        );
        for (id, wanted) in [
            ("ent:a", [0., 0.]),
            ("ent:b", [width, 0.]),
            ("ent:c", [width + 0.01, 0.03]),
            ("ent:d", [0.01, 0.03]),
        ] {
            let found = at(&sketch, id);
            let off = (found[0] - wanted[0]).hypot(found[1] - wanted[1]);
            assert!(off < 1e-6, "{width} {id}: {found:?} instead of {wanted:?}");
        }
    }
}

#[test]
fn contradictions_keep_their_reason_and_coordinates() {
    let clash = json!({"type": "distance", "id": "con:clash", "target": {"line": "ent:ab"}, "expr": "0.05 m"});
    let mut sketch = parallelogram(0.04, Some(clash));
    let before = sketch.entities.clone();
    let status = solve_sketch(&mut sketch, &SolverOptions::default()).unwrap();
    assert!(
        matches!(status, SolveStatus::Contradictory { .. }),
        "{status:?}"
    );
    assert_eq!(sketch.entities, before);
}

#[test]
fn random_large_changes_are_solved() {
    let mut state = 7_u64;
    let mut random = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state % 1_000_000) as f64 / 1e6
    };
    let id = ["ent:a", "ent:b", "ent:c", "ent:d"];
    let mut refused = Vec::new();
    for case in 0..1000 {
        // Widths of 3 to 300 mm, heights of 2 to 200 mm and shears up to 45 degrees.
        let mut shape = || {
            let (width, height) = (
                0.003 * 100_f64.powf(random()),
                0.002 * 100_f64.powf(random()),
            );
            let shear = (2. * random() - 1.) * height;
            [
                [0., 0.],
                [width, 0.],
                [width + shear, height],
                [shear, height],
            ]
        };
        let (old, new): ([[f64; 2]; 4], [[f64; 2]; 4]) = (shape(), shape());
        let span = |a: usize, b: usize| (new[a][0] - new[b][0]).hypot(new[a][1] - new[b][1]);
        let mut sketch = parallelogram(0.04, None);
        for (entity, [x, y]) in sketch.entities.iter_mut().zip(old) {
            *entity =
                serde_json::from_value(json!({"type": "point", "id": entity.id(), "x": x, "y": y}))
                    .unwrap();
        }
        // Even cases measure two sides and rely on parallels, odd ones measure all four.
        let pairs: &[(usize, usize)] = match case % 2 {
            0 => &[(0, 1), (1, 2), (0, 2)],
            _ => &[(0, 1), (1, 2), (0, 2), (2, 3), (3, 0)],
        };
        sketch
            .constraints
            .truncate(if case % 2 == 0 { 3 } else { 1 });
        for (n, (a, b)) in pairs.iter().enumerate() {
            let length = json!({"type": "distance", "id": format!("con:{n}"), "target": {"a": id[*a], "b": id[*b]}, "expr": format!("{} m", span(*a, *b))});
            sketch
                .constraints
                .push(serde_json::from_value(length).unwrap());
        }
        let status = solve_sketch(&mut sketch, &SolverOptions::default()).unwrap();
        if !matches!(status, SolveStatus::Solved { .. }) {
            refused.push(case);
            continue;
        }
        for (a, b) in pairs {
            let (from, to) = (at(&sketch, id[*a]), at(&sketch, id[*b]));
            let length = (from[0] - to[0]).hypot(from[1] - to[1]);
            assert!((length - span(*a, *b)).abs() < 1e-8, "{case}: {length}");
        }
    }
    // 25 without the steps; case 567 ends almost flat and stays out of reach.
    assert!(refused.len() <= 1, "{refused:?}");
}
