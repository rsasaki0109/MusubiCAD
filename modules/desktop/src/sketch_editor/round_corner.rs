//! ADR-133: replace the corner of two lines with a tangent arc.
use super::*;
use opencad_feature::param_apply::solved_sketch_copy;
use opencad_sketch::{ArcEntity, SolveState};

/// Largest distance (m) that the solver may move anything while an edit keeps the shape.
pub(super) const HELD_TOLERANCE_M: f64 = 1e-7;
/// Lines closer than this (sine of the angle) to one direction have no corner.
const MIN_CORNER_SINE: f64 = 1e-6;
/// Shortest piece (m) of a line that has to remain beside the arc.
const MIN_REMAINING_M: f64 = 1e-6;

/// Points where exactly two ordinary lines meet, and a free ID for the arc.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SketchCornerTargets {
    pub points: Vec<String>,
    pub suggested_id: String,
}

fn point_id(name: &str, part: &str) -> Result<EntityId> {
    EntityId::new(format!("{name}_{part}"))
}

/// The two ordinary lines that meet at `corner`, if nothing else ordinary does.
fn lines<'a>(sketch: &'a Sketch, corner: &str) -> Option<[&'a LineEntity; 2]> {
    if !point_constraint_allowed(sketch, corner) {
        return None;
    }
    let mut users = sketch
        .entities
        .iter()
        .filter(|e| !e.is_construction() && e.point_refs().iter().any(|p| p.as_str() == corner));
    match (users.next(), users.next(), users.next()) {
        (Some(SketchEntity::Line(a)), Some(SketchEntity::Line(b)), None) => Some([a, b]),
        _ => None,
    }
}

pub(super) fn targets(sketch: &Sketch) -> Result<SketchCornerTargets> {
    let points = sketch
        .entities
        .iter()
        .map(|e| e.id().as_str())
        .filter(|id| lines(sketch, id).is_some())
        .map(Into::into)
        .collect();
    let taken = |name: &str| {
        let ours = |id: &str| {
            id.split_once(':')
                .is_some_and(|(_, id)| id == name || id.starts_with(&format!("{name}_")))
        };
        sketch
            .entities
            .iter()
            .flat_map(SketchEntity::defined_ids)
            .any(|id| ours(id.as_str()))
            || sketch.constraints.iter().any(|c| ours(c.id().as_str()))
    };
    let count = sketch.entities.len() + sketch.constraints.len() + 1;
    let suggested_id = (1..=count)
        .map(|n| format!("round_{n}"))
        .find(|name| !taken(name))
        .map(|name| format!("ent:{name}"))
        .ok_or_else(|| OpenCadError::validation("no free corner identity"))?;
    Ok(SketchCornerTargets {
        points,
        suggested_id,
    })
}

pub(super) fn position(sketch: &Sketch, id: &str) -> Result<[f64; 2]> {
    match sketch.find_entity(id) {
        Some(SketchEntity::Point(PointEntity {
            x: Coord::Literal(x),
            y: Coord::Literal(y),
            ..
        })) => Ok([*x, *y]),
        _ => Err(OpenCadError::validation(format!(
            "point '{id}' has no solved position"
        ))),
    }
}

pub(super) fn dof(solved: &Sketch) -> i32 {
    match solved.solve_state {
        SolveState::UnderConstrained { dof } => dof,
        _ => 0,
    }
}

/// Whether the lines can simply end earlier: no dimension measures them or the
/// corner, and nothing else uses the corner.
fn can_shorten(sketch: &Sketch, corner: &str, ends: [&LineEntity; 2]) -> bool {
    let is_line = |id: &EntityId| ends.iter().any(|line| line.base.id == *id);
    let used_elsewhere = sketch
        .entities
        .iter()
        .any(|e| !is_line(e.id()) && e.point_refs().iter().any(|p| p.as_str() == corner));
    !used_elsewhere
        && sketch.constraints.iter().all(|constraint| {
            let refs = constraint.entity_refs();
            !refs.iter().any(|id| id.as_str() == corner)
                && (!refs.into_iter().any(is_line)
                    || matches!(
                        constraint,
                        Constraint::Horizontal { .. }
                            | Constraint::Vertical { .. }
                            | Constraint::Parallel { .. }
                            | Constraint::Perpendicular { .. }
                            | Constraint::Angle { .. }
                            | Constraint::DirectedAngle { .. }
                            | Constraint::Tangent { .. }
                    ))
        })
}

/// The arc in place of the corner, in sketch coordinates (m).
struct Round {
    center: [f64; 2],
    /// Where the arc leaves the first and the second line.
    ends: [[f64; 2]; 2],
}

fn round(corner: [f64; 2], far: [[f64; 2]; 2], radius: f64) -> Result<Round> {
    let mut ways = [[0.; 2]; 2];
    let mut lengths = [0.; 2];
    for i in 0..2 {
        let d = [far[i][0] - corner[0], far[i][1] - corner[1]];
        lengths[i] = d[0].hypot(d[1]);
        if !lengths[i].is_finite() || lengths[i] <= MIN_REMAINING_M {
            return Err(OpenCadError::validation(
                "a line at the corner has no length",
            ));
        }
        ways[i] = d.map(|v| v / lengths[i]);
    }
    let [u, v] = ways;
    let sine = (u[0] * v[1] - u[1] * v[0]).abs();
    if sine < MIN_CORNER_SINE {
        return Err(OpenCadError::validation(
            "the two lines run along one direction, so there is no corner to round",
        ));
    }
    // cot(half the angle between the lines)
    let cot = (1. + u[0] * v[0] + u[1] * v[1]) / sine;
    let cut = radius * cot;
    let room = lengths[0].min(lengths[1]) - MIN_REMAINING_M;
    if cut > room {
        return Err(OpenCadError::validation(format!(
            "the radius does not fit: the shorter line at this corner allows less than {:.3} mm",
            room / cot * 1000.
        )));
    }
    let ends = ways.map(|w| [corner[0] + w[0] * cut, corner[1] + w[1] * cut]);
    let middle = [u[0] + v[0], u[1] + v[1]];
    let half = middle[0].hypot(middle[1]);
    let reach = radius.hypot(cut);
    Ok(Round {
        center: [
            corner[0] + middle[0] / half * reach,
            corner[1] + middle[1] / half * reach,
        ],
        ends,
    })
}

pub(super) fn names_parameter(coord: &Coord) -> bool {
    matches!(coord, Coord::Expr(e) if !opencad_graph::parameter_names_in_expr(e.as_str()).is_empty())
}

pub(super) fn patch(doc: &OcadDocument, edit: &SketchEdit) -> Result<DesignPatch> {
    let [SketchForm::RoundCorner { id, corner, radius }] = edit.operations.as_slice() else {
        return Err(OpenCadError::validation(
            "round_corner must be the sole sketch form operation",
        ));
    };
    let sketch = authored(doc, &edit.sketch_id)?;
    let old = lines(sketch, corner).ok_or_else(|| {
        OpenCadError::validation(format!(
            "'{corner}' is not a corner: exactly two ordinary lines have to share this point"
        ))
    })?;
    for consumer in profile_consumers(doc, &edit.sketch_id) {
        let mut prepared = sketch.clone();
        opencad_feature::prepare_sketch(&mut prepared)?;
        let profile = opencad_feature::resolve_sketch_profile(&prepared, &consumer.profile_ref);
        if profile.is_some_and(|p| old.iter().any(|l| p.entity_ids.contains(&l.base.id))) {
            return Err(OpenCadError::validation(format!(
                "feature '{}' already uses this outline; round the corner before that feature is made, or use a fillet on its edge",
                consumer.feature_id
            )));
        }
    }
    let values = opencad_graph::evaluate_param_graph_strict(&doc.parameters)?;
    let radius_source = coord(doc, radius, false)?;
    let radius_m = opencad_graph::eval_length_expr_strict(radius, &values)?;
    if !radius_m.is_finite() || radius_m <= 0. {
        return Err(OpenCadError::validation("the radius must be positive"));
    }
    let far = old.map(|line| {
        if line.start.as_str() == corner {
            line.end.as_str()
        } else {
            line.start.as_str()
        }
    });
    let solved = solved_sketch_copy(sketch, &values)?;
    if dof(&solved) > 0
        && [corner.as_str(), far[0], far[1]].iter().any(|id| {
            matches!(sketch.find_entity(id), Some(SketchEntity::Point(p)) if names_parameter(&p.x) || names_parameter(&p.y))
        })
    {
        return Err(OpenCadError::validation(
            "these points follow parameters through their coordinates, which an arc cannot follow; add dimensions until the sketch is fully constrained first",
        ));
    }
    let made = round(
        position(&solved, corner)?,
        [position(&solved, far[0])?, position(&solved, far[1])?],
        radius_m,
    )?;

    // Arcs are stored counterclockwise; find the line on which this one starts.
    let from = made
        .ends
        .map(|p| [p[0] - made.center[0], p[1] - made.center[1]]);
    let first = usize::from(from[0][0] * from[1][1] - from[0][1] * from[1][0] < 0.);
    let start = from[first][1].atan2(from[first][0]);
    let turn = |v: [f64; 2]| (v[1].atan2(v[0]) - start).rem_euclid(std::f64::consts::TAU);
    let name = id.as_str();
    let ends = if first == 0 {
        [point_id(name, "start")?, point_id(name, "end")?]
    } else {
        [point_id(name, "end")?, point_id(name, "start")?]
    };
    let center = point_id(name, "center")?;
    let constraint = |part: &str| {
        ConstraintId::new(format!(
            "con:{}_{part}",
            name.strip_prefix("ent:").unwrap_or(name)
        ))
    };
    let add = |entity| PatchOperation::AddSketchEntity {
        sketch_id: edit.sketch_id.clone(),
        entity,
    };
    let constrain = |constraint| PatchOperation::AddSketchConstraint {
        sketch_id: edit.sketch_id.clone(),
        constraint,
    };
    let length = |v: f64| Coord::expr(format!("{:.12} mm", v * 1000.));
    let mut ops = Vec::new();
    for (id, at) in [
        (&center, made.center),
        (&ends[0], made.ends[0]),
        (&ends[1], made.ends[1]),
    ] {
        ops.push(add(SketchEntity::Point(PointEntity {
            base: base(id.as_str(), false)?,
            x: length(at[0])?,
            y: length(at[1])?,
        })));
    }
    // The shortened lines keep their IDs, or join the originals as new lines.
    let shorten = can_shorten(sketch, corner, old);
    let mut sides = Vec::new();
    for (i, part) in ["a", "b"].into_iter().enumerate() {
        let mut line = old[i].clone();
        if !shorten {
            line.base = base(&format!("{name}_{part}"), false)?;
        }
        if line.start.as_str() == corner {
            line.start = ends[i].clone();
        } else {
            line.end = ends[i].clone();
        }
        sides.push(line.base.id.clone());
        if shorten {
            ops.push(PatchOperation::ReplaceSketchEntity {
                sketch_id: edit.sketch_id.clone(),
                entity: SketchEntity::Line(line),
            });
        } else {
            ops.push(PatchOperation::SetSketchConstruction {
                sketch_id: edit.sketch_id.clone(),
                entity_id: old[i].base.id.as_str().into(),
                construction: true,
            });
            ops.push(add(SketchEntity::Line(line)));
        }
    }
    if shorten {
        ops.push(PatchOperation::RemoveSketchEntity {
            sketch_id: edit.sketch_id.clone(),
            entity_id: corner.clone(),
        });
    }
    // Between level and upright lines the arc never turns. Otherwise it has no
    // angles of its own and follows the lines (ADR-142).
    let fixed = old.iter().all(|line| {
        sketch.constraints.iter().any(|c| {
            matches!(c, Constraint::Horizontal { line: l, .. } | Constraint::Vertical { line: l, .. } if *l == line.base.id)
        })
    });
    ops.push(add(SketchEntity::Arc(ArcEntity {
        base: base(name, false)?,
        center,
        radius: radius_source,
        start_angle: fixed.then_some(Coord::Literal(start)),
        end_angle: fixed.then_some(Coord::Literal(start + turn(from[1 - first]))),
        start_point: Some(ends[first].clone()),
        end_point: Some(ends[1 - first].clone()),
        resolved_angles_rad: None,
    })));
    ops.push(constrain(Constraint::Radius {
        id: constraint("radius")?,
        target: EntityId::new(name)?,
        expr: Expression::new(radius)?,
    }));
    if !shorten {
        // Both lines start at the far point, so this holds the arc's end on the
        // original line, on the side where it is.
        for (i, part) in ["line_a", "line_b"].into_iter().enumerate() {
            let (id, old, line) = (constraint(part)?, &old[i].base.id, sides[i].clone());
            let has = |wanted: fn(&Constraint) -> bool| {
                let mut on_line = sketch
                    .constraints
                    .iter()
                    .filter(|c| c.entity_refs() == [old]);
                on_line.any(wanted)
            };
            // The same for a level or an upright line, but linear, so that the
            // solver also follows large changes of its length.
            ops.push(constrain(
                if has(|c| matches!(c, Constraint::Horizontal { .. })) {
                    Constraint::Horizontal { id, line }
                } else if has(|c| matches!(c, Constraint::Vertical { .. })) {
                    Constraint::Vertical { id, line }
                } else {
                    Constraint::Parallel {
                        id,
                        line_a: old.clone(),
                        line_b: line,
                    }
                },
            ));
        }
    }
    let solve = |ops: &[PatchOperation]| -> Result<Sketch> {
        let mut candidate = doc.clone();
        opencad_file::apply_patch_to_document(&mut candidate, &DesignPatch::new(ops.to_vec()))?;
        solved_sketch_copy(authored(&candidate, &edit.sketch_id)?, &values)
    };
    // A line whose direction something already fixes is tangent as it is. A
    // second equation for it would make a fully constrained sketch redundant.
    let mut result = solve(&ops)?;
    for (side, part) in sides.iter().zip(["smooth_a", "smooth_b"]) {
        let mut tried = ops.clone();
        tried.push(constrain(Constraint::Tangent {
            id: constraint(part)?,
            line: side.clone(),
            curve: EntityId::new(name)?,
        }));
        if let Ok(next) = solve(&tried) {
            if dof(&next) < dof(&result) {
                (ops, result) = (tried, next);
            }
        }
    }
    let mut expected = vec![
        (point_id(name, "center")?, made.center),
        (ends[0].clone(), made.ends[0]),
        (ends[1].clone(), made.ends[1]),
    ];
    for entity in &solved.entities {
        if matches!(entity, SketchEntity::Point(_)) && !(shorten && entity.id().as_str() == corner)
        {
            expected.push((
                entity.id().clone(),
                position(&solved, entity.id().as_str())?,
            ));
        }
    }
    for (id, at) in expected {
        let now = position(&result, id.as_str())?;
        let moved = (now[0] - at[0]).hypot(now[1] - at[1]);
        if moved.is_nan() || moved > HELD_TOLERANCE_M {
            return Err(OpenCadError::validation(format!(
                "rounding this corner would move point '{id}' by {:.6} mm; add dimensions until the sketch is fully constrained, or remove the constraint that moves it",
                moved * 1000.
            )));
        }
    }
    DesignPatch::new(ops).with_revision_precondition(&document_design_state(doc))
}
