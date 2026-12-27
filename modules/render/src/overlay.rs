//! Sketch entity overlays projected into 3D viewport space.

use indexmap::IndexMap;
use opencad_core::{EntityId, Expression, OpenCadError, Result};
use opencad_graph::{eval_angle_expr, eval_length_expr};
use opencad_sketch::{
    constraint::{Constraint, DistanceTarget, EntityRef, EqualTarget, LineEnd, RectangleEdge},
    entity::{
        ArcEntity, Coord, CubicBezierEntity, EllipseEntity, EntityBase, LineEntity, SketchEntity,
    },
    workplane::{GlobalPlane, Workplane},
    Sketch,
};

use std::f64::consts::TAU;

use crate::label_layout::{place, Screen};
use crate::stroke_font::{append_text_lines, GLYPH_HEIGHT};

const CIRCLE_SEGMENTS: usize = 32;
const SYMBOL_SIZE_M: f64 = 0.003;
const SYMBOL_OFFSET_M: f64 = 0.0015;

/// A line segment drawn over the solid body.
#[derive(Debug, Clone, PartialEq)]
pub struct OverlayLine {
    pub start: [f32; 3],
    pub end: [f32; 3],
    pub construction: bool,
    pub sketch_id: Option<String>,
    pub entity_id: Option<String>,
    /// Kind of the sketch entity a line belongs to, such as `line` or `arc`.
    pub entity_kind: Option<&'static str>,
    pub segment_index: Option<usize>,
}

/// Resolved sketch entity behind a pickable overlay line index.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PickableSketchLine {
    pub sketch_id: String,
    pub entity_id: String,
    pub entity_kind: &'static str,
    pub segment_index: Option<usize>,
    pub construction: bool,
}

/// Text label anchored on the sketch plane.
#[derive(Debug, Clone, PartialEq)]
pub struct OverlayLabel {
    pub position: [f32; 3],
    pub text: String,
    pub right: [f32; 3],
    pub up: [f32; 3],
}

/// Sketch edges projected to world-space line segments.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SketchOverlay {
    pub lines: Vec<OverlayLine>,
    pub dimension_lines: Vec<OverlayLine>,
    pub symbol_lines: Vec<OverlayLine>,
    pub labels: Vec<OverlayLabel>,
}

impl SketchOverlay {
    pub fn is_empty(&self) -> bool {
        self.lines.is_empty() && self.labels.is_empty()
    }

    pub fn model_line_vertices(&self) -> Vec<[f32; 3]> {
        line_vertices_for(self, false)
    }

    pub fn construction_line_vertices(&self) -> Vec<[f32; 3]> {
        line_vertices_for(self, true)
    }

    pub fn line_vertices(&self) -> Vec<[f32; 3]> {
        let mut vertices = self.model_line_vertices();
        vertices.extend(self.construction_line_vertices());
        vertices
    }

    pub fn label_line_vertices(&self, scale: f32) -> Vec<[f32; 3]> {
        let mut vertices = self.dimension_line_vertices();
        vertices.extend(self.symbol_line_vertices());
        for label in &self.labels {
            append_text_lines(
                &label.text,
                label.position,
                label.right,
                label.up,
                scale,
                &mut vertices,
            );
        }
        vertices
    }

    /// Build label strokes aligned to a camera-facing billboard basis.
    ///
    /// Labels that would overlap on the screen are moved apart; a line ties one
    /// that moved further than its neighbour row to its place. `depth_bias`
    /// holds the eye of a perspective view.
    pub fn label_line_vertices_billboard(
        &self,
        scale: f32,
        text_right: [f32; 3],
        text_up: [f32; 3],
        depth_bias: Option<([f32; 3], f32)>,
    ) -> Vec<[f32; 3]> {
        let mut vertices = self.dimension_line_vertices();
        vertices.extend(self.symbol_line_vertices());
        let screen = Screen {
            right: text_right,
            up: text_up,
            eye: depth_bias.map(|(eye, _)| eye),
        };
        for (label, placed) in self.labels.iter().zip(place(&self.labels, scale, &screen)) {
            vertices.extend(placed.leader.into_iter().flatten());
            append_text_lines(
                &label.text,
                placed.position,
                text_right,
                text_up,
                scale,
                &mut vertices,
            );
        }
        if let Some((eye, offset_m)) = depth_bias {
            bias_vertices_toward_camera(&mut vertices, eye, offset_m);
        }
        vertices
    }

    fn symbol_line_vertices(&self) -> Vec<[f32; 3]> {
        let mut vertices = Vec::new();
        for line in &self.symbol_lines {
            vertices.push(line.start);
            vertices.push(line.end);
        }
        vertices
    }

    fn dimension_line_vertices(&self) -> Vec<[f32; 3]> {
        let mut vertices = Vec::new();
        for line in &self.dimension_lines {
            vertices.push(line.start);
            vertices.push(line.end);
        }
        vertices
    }

    pub fn highlight_line_vertices(&self, line_index: usize) -> Vec<[f32; 3]> {
        self.lines
            .get(line_index)
            .map(|line| vec![line.start, line.end])
            .unwrap_or_default()
    }

    /// Map a GPU pick line index to the source sketch entity, when known.
    pub fn pickable_line_at(&self, line_index: usize) -> Option<PickableSketchLine> {
        let line = self.lines.get(line_index)?;
        let sketch_id = line.sketch_id.clone()?;
        let entity_id = line.entity_id.clone()?;
        let entity_kind = line.entity_kind?;
        Some(PickableSketchLine {
            sketch_id,
            entity_id,
            entity_kind,
            segment_index: line.segment_index,
            construction: line.construction,
        })
    }
}

/// Size (m) of one unit of the stroke font: labels are 3% of the diagonal high.
pub fn label_scale_for_bounds(diagonal: f32) -> f32 {
    (diagonal * 0.03).max(1e-6) / GLYPH_HEIGHT
}

/// Small world-space pull toward the camera to keep labels above coplanar solids.
pub fn label_depth_offset_for_bounds(diagonal: f32) -> f32 {
    (diagonal * 0.002).max(0.0001)
}

/// Nudge overlay vertices slightly toward `eye` to reduce depth fighting.
pub fn bias_vertices_toward_camera(vertices: &mut [[f32; 3]], eye: [f32; 3], offset_m: f32) {
    if offset_m <= 0.0 {
        return;
    }
    for vertex in vertices {
        let dx = eye[0] - vertex[0];
        let dy = eye[1] - vertex[1];
        let dz = eye[2] - vertex[2];
        let len = (dx * dx + dy * dy + dz * dz).sqrt();
        if len <= f32::EPSILON {
            continue;
        }
        let scale = offset_m / len;
        vertex[0] += dx * scale;
        vertex[1] += dy * scale;
        vertex[2] += dz * scale;
    }
}

fn line_vertices_for(overlay: &SketchOverlay, construction: bool) -> Vec<[f32; 3]> {
    let mut vertices = Vec::new();
    for line in overlay
        .lines
        .iter()
        .filter(|line| line.construction == construction)
    {
        vertices.push(line.start);
        vertices.push(line.end);
    }
    vertices
}

fn overlay_line(start: [f32; 3], end: [f32; 3], construction: bool) -> OverlayLine {
    OverlayLine {
        start,
        end,
        construction,
        sketch_id: None,
        entity_id: None,
        entity_kind: None,
        segment_index: None,
    }
}

fn pickable_overlay_line(
    start: [f32; 3],
    end: [f32; 3],
    construction: bool,
    sketch_id: &str,
    entity_id: &str,
    entity_kind: &'static str,
    segment_index: Option<usize>,
) -> OverlayLine {
    OverlayLine {
        start,
        end,
        construction,
        sketch_id: Some(sketch_id.to_string()),
        entity_id: Some(entity_id.to_string()),
        entity_kind: Some(entity_kind),
        segment_index,
    }
}

/// Build overlay lines and constraint labels from solved sketches.
pub fn build_sketch_overlay(
    sketches: &[Sketch],
    values: &IndexMap<String, f64>,
) -> Result<SketchOverlay> {
    let mut overlay = SketchOverlay::default();
    for sketch in sketches {
        if matches!(sketch.workplane, Workplane::DatumPlane { .. }) {
            return Err(opencad_core::OpenCadError::validation(
                "resolve datum plane before building overlay",
            ));
        }
        append_sketch_lines(sketch, values, &mut overlay.lines)?;
        append_constraint_labels(sketch, values, &mut overlay)?;
    }
    Ok(overlay)
}

fn append_sketch_lines(
    sketch: &Sketch,
    values: &IndexMap<String, f64>,
    lines: &mut Vec<OverlayLine>,
) -> Result<()> {
    let points = point_map(sketch, values)?;
    let sketch_id = sketch.id.as_str();
    for entity in &sketch.entities {
        match entity {
            SketchEntity::Line(line) => {
                let start = points.get(line.start.as_str()).ok_or_else(|| {
                    OpenCadError::not_found(format!("point '{}'", line.start.as_str()))
                })?;
                let end = points.get(line.end.as_str()).ok_or_else(|| {
                    OpenCadError::not_found(format!("point '{}'", line.end.as_str()))
                })?;
                lines.push(pickable_overlay_line(
                    plane_to_world(&sketch.workplane, start),
                    plane_to_world(&sketch.workplane, end),
                    line.base.construction,
                    sketch_id,
                    line.base.id.as_str(),
                    "line",
                    None,
                ));
            }
            SketchEntity::Circle(circle) => {
                let center = points.get(circle.center.as_str()).ok_or_else(|| {
                    OpenCadError::not_found(format!("point '{}'", circle.center.as_str()))
                })?;
                let radius = eval_coord(&circle.radius, values)?;
                append_circle_lines(
                    &sketch.workplane,
                    center,
                    radius,
                    circle.base.construction,
                    sketch_id,
                    circle.base.id.as_str(),
                    lines,
                );
            }
            SketchEntity::Arc(arc) => {
                let path = arc_path(sketch, arc, &points, values)?;
                append_path(sketch, &arc.base, "arc", &path, lines);
            }
            SketchEntity::Ellipse(ellipse) => {
                let path = ellipse_path(ellipse, &points)?;
                append_path(sketch, &ellipse.base, "ellipse", &path, lines);
            }
            SketchEntity::CubicBezier(curve) => {
                let path = cubic_path(curve, &points)?;
                append_path(sketch, &curve.base, "cubic_bezier", &path, lines);
            }
            SketchEntity::Point(_) | SketchEntity::Rectangle(_) => {}
        }
    }
    Ok(())
}

fn append_constraint_labels(
    sketch: &Sketch,
    values: &IndexMap<String, f64>,
    overlay: &mut SketchOverlay,
) -> Result<()> {
    if sketch.constraints.is_empty() {
        return Ok(());
    }

    let points = point_map(sketch, values)?;
    let centroid = sketch_centroid(&points);
    let (right, up) = workplane_basis(&sketch.workplane);

    for constraint in &sketch.constraints {
        match constraint {
            Constraint::Distance { target, expr, .. } => {
                let text = format_dimension_expr(expr, values)?;
                let (anchor, outward) = distance_anchor(sketch, &points, target, centroid)?;
                let offset = label_offset_distance(sketch, &points, target);
                let position = offset_point(&sketch.workplane, anchor, outward, offset);
                overlay.labels.push(OverlayLabel {
                    position,
                    text,
                    right,
                    up,
                });
                if let Some(dimension_line) = dimension_witness_line(
                    &sketch.workplane,
                    sketch,
                    &points,
                    target,
                    outward,
                    offset,
                ) {
                    overlay.dimension_lines.push(dimension_line);
                }
            }
            Constraint::Horizontal { line, .. } => {
                let Some((anchor, outward)) = line_anchor(sketch, &points, line, centroid) else {
                    continue;
                };
                overlay.labels.push(OverlayLabel {
                    position: offset_point(&sketch.workplane, anchor, outward, 0.002),
                    text: "H".to_string(),
                    right,
                    up,
                });
            }
            Constraint::Vertical { line, .. } => {
                let Some((anchor, outward)) = line_anchor(sketch, &points, line, centroid) else {
                    continue;
                };
                overlay.labels.push(OverlayLabel {
                    position: offset_point(&sketch.workplane, anchor, outward, 0.002),
                    text: "V".to_string(),
                    right,
                    up,
                });
            }
            Constraint::Radius { target, expr, .. } => {
                let text = format!("R{}", format_dimension_expr(expr, values)?);
                if let Some(position) = circle_label_position(sketch, &points, target, values)? {
                    overlay.labels.push(OverlayLabel {
                        position,
                        text,
                        right,
                        up,
                    });
                }
            }
            Constraint::Diameter { target, expr, .. } => {
                let text = format!("D{}", format_dimension_expr(expr, values)?);
                if let Some(position) = circle_label_position(sketch, &points, target, values)? {
                    overlay.labels.push(OverlayLabel {
                        position,
                        text,
                        right,
                        up,
                    });
                }
            }
            Constraint::Coincident { a, b, .. } => {
                let Some(point) = coincident_anchor(sketch, &points, a, b) else {
                    continue;
                };
                append_coincident_symbol(&sketch.workplane, point, &mut overlay.symbol_lines);
            }
            Constraint::Parallel { line_a, line_b, .. } => {
                let Some(anchor) = pair_line_anchor(sketch, &points, line_a, line_b, centroid)
                else {
                    continue;
                };
                overlay.labels.push(OverlayLabel {
                    position: plane_to_world(&sketch.workplane, &anchor),
                    text: "//".to_string(),
                    right,
                    up,
                });
            }
            Constraint::Perpendicular { line_a, line_b, .. } => {
                let (Some(anchor), Some(dir)) =
                    perpendicular_symbol_anchor(sketch, &points, line_a, line_b, centroid)
                else {
                    continue;
                };
                append_perpendicular_symbol(
                    &sketch.workplane,
                    anchor,
                    dir,
                    &mut overlay.symbol_lines,
                );
            }
            Constraint::Equal { a, b, .. } => {
                let Some(anchor) = equal_anchor(sketch, &points, values, a, b, centroid) else {
                    continue;
                };
                overlay.labels.push(OverlayLabel {
                    position: offset_point(&sketch.workplane, anchor, [0.0, 0.0], SYMBOL_OFFSET_M),
                    text: "=".to_string(),
                    right,
                    up,
                });
            }
            Constraint::Angle {
                line_a,
                line_b,
                expr,
                ..
            }
            | Constraint::DirectedAngle {
                line_a,
                line_b,
                expr,
                ..
            } => {
                let Some(anchor) = pair_line_anchor(sketch, &points, line_a, line_b, centroid)
                else {
                    continue;
                };
                let degrees = eval_angle_expr(expr.as_str(), values)?.to_degrees();
                overlay.labels.push(OverlayLabel {
                    position: plane_to_world(&sketch.workplane, &anchor),
                    text: format!("<{}", format_angle_degrees(degrees)),
                    right,
                    up,
                });
            }
            Constraint::PointOnLine { line, .. }
            | Constraint::Midpoint { line, .. }
            | Constraint::Symmetric { line, .. }
            | Constraint::Tangent { line, .. } => {
                let Some((anchor, outward)) = line_anchor(sketch, &points, line, centroid) else {
                    continue;
                };
                let text = match constraint {
                    Constraint::PointOnLine { .. } => "P",
                    Constraint::Midpoint { .. } => "M",
                    Constraint::Symmetric { .. } => "S",
                    _ => "T",
                };
                overlay.labels.push(OverlayLabel {
                    position: offset_point(&sketch.workplane, anchor, outward, 0.002),
                    text: text.to_string(),
                    right,
                    up,
                });
            }
        }
    }

    Ok(())
}

/// Angle label text in degrees, without trailing zeros (`30`, `22.5`).
fn format_angle_degrees(degrees: f64) -> String {
    let text = format!("{degrees:.2}");
    text.trim_end_matches('0').trim_end_matches('.').to_string()
}

fn format_dimension_expr(expr: &Expression, values: &IndexMap<String, f64>) -> Result<String> {
    let meters = eval_length_expr(expr.as_str(), values)?;
    Ok(format_length_label(meters))
}

fn format_length_label(meters: f64) -> String {
    let mm = meters * 1000.0;
    if mm.abs() >= 100.0 {
        format!("{:.0} mm", mm)
    } else if mm.abs() >= 10.0 {
        format!("{:.1} mm", mm)
    } else {
        format!("{:.2} mm", mm)
    }
}

fn distance_anchor(
    sketch: &Sketch,
    points: &IndexMap<String, [f64; 2]>,
    target: &DistanceTarget,
    centroid: [f64; 2],
) -> Result<([f64; 2], [f64; 2])> {
    match target {
        DistanceTarget::LineLength { line } => line_anchor(sketch, points, line, centroid)
            .ok_or_else(|| OpenCadError::not_found(format!("line '{}'", line.as_str()))),
        DistanceTarget::PointToPoint { a, b } => {
            let start = *points
                .get(a.as_str())
                .ok_or_else(|| OpenCadError::not_found(format!("point '{}'", a.as_str())))?;
            let end = *points
                .get(b.as_str())
                .ok_or_else(|| OpenCadError::not_found(format!("point '{}'", b.as_str())))?;
            Ok((
                midpoint(start, end),
                outward_from_segment(start, end, centroid),
            ))
        }
        DistanceTarget::RectangleDimension { rectangle, edge } => {
            rectangle_edge_anchor(sketch, points, rectangle, *edge, centroid)
        }
    }
}

fn label_offset_distance(
    sketch: &Sketch,
    points: &IndexMap<String, [f64; 2]>,
    target: &DistanceTarget,
) -> f64 {
    let length = match target {
        DistanceTarget::LineLength { line } => line_length(sketch, points, line),
        DistanceTarget::PointToPoint { a, b } => {
            let start = points.get(a.as_str()).copied().unwrap_or([0.0, 0.0]);
            let end = points.get(b.as_str()).copied().unwrap_or([0.0, 0.0]);
            segment_length(start, end)
        }
        DistanceTarget::RectangleDimension { rectangle, edge } => {
            rectangle_edge_length(sketch, points, rectangle, *edge)
        }
    };
    length * 0.12 + 0.002
}

fn dimension_witness_line(
    workplane: &Workplane,
    sketch: &Sketch,
    points: &IndexMap<String, [f64; 2]>,
    target: &DistanceTarget,
    outward: [f64; 2],
    offset: f64,
) -> Option<OverlayLine> {
    let (start, end) = segment_endpoints(sketch, points, target)?;
    let witness_start = offset_point(workplane, start, outward, offset * 0.75);
    let witness_end = offset_point(workplane, end, outward, offset * 0.75);
    Some(overlay_line(witness_start, witness_end, true))
}

fn segment_endpoints(
    sketch: &Sketch,
    points: &IndexMap<String, [f64; 2]>,
    target: &DistanceTarget,
) -> Option<([f64; 2], [f64; 2])> {
    match target {
        DistanceTarget::LineLength { line } => line_endpoints(sketch, points, line),
        DistanceTarget::PointToPoint { a, b } => {
            let start = *points.get(a.as_str())?;
            let end = *points.get(b.as_str())?;
            Some((start, end))
        }
        DistanceTarget::RectangleDimension { rectangle, edge } => {
            rectangle_edge_endpoints(sketch, points, rectangle, *edge)
        }
    }
}

fn line_anchor(
    sketch: &Sketch,
    points: &IndexMap<String, [f64; 2]>,
    line_id: &EntityId,
    centroid: [f64; 2],
) -> Option<([f64; 2], [f64; 2])> {
    let (start, end) = line_endpoints(sketch, points, line_id)?;
    let anchor = midpoint(start, end);
    let outward = outward_from_segment(start, end, centroid);
    Some((anchor, outward))
}

fn circle_label_position(
    sketch: &Sketch,
    points: &IndexMap<String, [f64; 2]>,
    target: &EntityId,
    values: &IndexMap<String, f64>,
) -> Result<Option<[f32; 3]>> {
    let anchor = curve_anchor(sketch, points, target, values, 0.35)?;
    Ok(anchor.map(|anchor| plane_to_world(&sketch.workplane, &anchor)))
}

/// A place inside a circle or arc: `fraction` of the radius along both axes from the
/// center of a circle, and as far from the center towards the middle of an arc.
fn curve_anchor(
    sketch: &Sketch,
    points: &IndexMap<String, [f64; 2]>,
    target: &EntityId,
    values: &IndexMap<String, f64>,
    fraction: f64,
) -> Result<Option<[f64; 2]>> {
    let (center, radius, direction) = match sketch.find_entity(target.as_str()) {
        Some(SketchEntity::Circle(circle)) => (&circle.center, &circle.radius, [1.0, 1.0]),
        Some(SketchEntity::Arc(arc)) => {
            let (start, sweep) = arc_sweep(sketch, arc)?;
            let (sin, cos) = (start + sweep / 2.0).sin_cos();
            let along = std::f64::consts::SQRT_2;
            (&arc.center, &arc.radius, [along * cos, along * sin])
        }
        _ => return Ok(None),
    };
    let center = points
        .get(center.as_str())
        .ok_or_else(|| OpenCadError::not_found(format!("point '{}'", center.as_str())))?;
    let distance = eval_coord(radius, values)? * fraction;
    Ok(Some([
        center[0] + direction[0] * distance,
        center[1] + direction[1] * distance,
    ]))
}

/// Start angle and counterclockwise sweep (rad) of an arc.
fn arc_sweep(sketch: &Sketch, arc: &ArcEntity) -> Result<(f64, f64)> {
    let (start, end) = opencad_sketch::solve::arc_angles(sketch, arc)?;
    let sweep = (end - start).rem_euclid(TAU);
    // Equal angles are a full turn, as in the kernel input.
    Ok((start, if sweep == 0.0 { TAU } else { sweep }))
}

/// Points along an arc, spaced like those of a circle. Its first and last are the
/// sketch points at its ends, so that it meets the curves that share them.
fn arc_path(
    sketch: &Sketch,
    arc: &ArcEntity,
    points: &IndexMap<String, [f64; 2]>,
    values: &IndexMap<String, f64>,
) -> Result<Vec<[f64; 2]>> {
    let point = |id: &EntityId| {
        points
            .get(id.as_str())
            .copied()
            .ok_or_else(|| OpenCadError::not_found(format!("point '{}'", id.as_str())))
    };
    let center = point(&arc.center)?;
    let radius = eval_coord(&arc.radius, values)?;
    let (start, sweep) = arc_sweep(sketch, arc)?;
    let segments =
        ((sweep / TAU * CIRCLE_SEGMENTS as f64).ceil() as usize).clamp(1, CIRCLE_SEGMENTS);
    let mut path: Vec<_> = (0..=segments)
        .map(|segment| {
            let (sin, cos) = (start + sweep * segment as f64 / segments as f64).sin_cos();
            [center[0] + radius * cos, center[1] + radius * sin]
        })
        .collect();
    if let Some(id) = &arc.start_point {
        path[0] = point(id)?;
    }
    if let Some(id) = &arc.end_point {
        path[segments] = point(id)?;
    }
    Ok(path)
}

/// Points around an ellipse, at even steps of its parameter.
fn ellipse_path(
    ellipse: &EllipseEntity,
    points: &IndexMap<String, [f64; 2]>,
) -> Result<Vec<[f64; 2]>> {
    let center = points
        .get(ellipse.center.as_str())
        .ok_or_else(|| OpenCadError::not_found(format!("point '{}'", ellipse.center.as_str())))?;
    let [major, minor, angle] = opencad_sketch::solve::ellipse_parameters(ellipse)?;
    let (axis_y, axis_x) = angle.sin_cos();
    let at = |segment: usize| {
        // The last point is exactly the first.
        let turn = (segment % CIRCLE_SEGMENTS) as f64 / CIRCLE_SEGMENTS as f64 * TAU;
        let (along, across) = (major * turn.cos(), minor * turn.sin());
        [
            center[0] + axis_x * along - axis_y * across,
            center[1] + axis_y * along + axis_x * across,
        ]
    };
    Ok((0..=CIRCLE_SEGMENTS).map(at).collect())
}

/// Points along a cubic curve, at even steps of its parameter.
fn cubic_path(
    curve: &CubicBezierEntity,
    points: &IndexMap<String, [f64; 2]>,
) -> Result<Vec<[f64; 2]>> {
    let mut controls = [[0.0; 2]; 4];
    for (control, id) in controls.iter_mut().zip(&curve.control_points) {
        *control = *points
            .get(id.as_str())
            .ok_or_else(|| OpenCadError::not_found(format!("point '{}'", id.as_str())))?;
    }
    let at = |segment: usize| {
        let t = segment as f64 / CIRCLE_SEGMENTS as f64;
        let u = 1.0 - t;
        let weights = [u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t];
        let sum = |axis: usize| controls.iter().zip(weights).map(|(c, w)| c[axis] * w).sum();
        [sum(0), sum(1)]
    };
    Ok((0..=CIRCLE_SEGMENTS).map(at).collect())
}

fn append_path(
    sketch: &Sketch,
    base: &EntityBase,
    kind: &'static str,
    path: &[[f64; 2]],
    lines: &mut Vec<OverlayLine>,
) {
    for (segment, ends) in path.windows(2).enumerate() {
        lines.push(pickable_overlay_line(
            plane_to_world(&sketch.workplane, &ends[0]),
            plane_to_world(&sketch.workplane, &ends[1]),
            base.construction,
            sketch.id.as_str(),
            base.id.as_str(),
            kind,
            Some(segment),
        ));
    }
}

fn rectangle_edge_anchor(
    sketch: &Sketch,
    points: &IndexMap<String, [f64; 2]>,
    rectangle_id: &EntityId,
    edge: RectangleEdge,
    centroid: [f64; 2],
) -> Result<([f64; 2], [f64; 2])> {
    let (start, end) = rectangle_edge_endpoints(sketch, points, rectangle_id, edge)
        .ok_or_else(|| OpenCadError::not_found(format!("rectangle '{}'", rectangle_id.as_str())))?;
    Ok((
        midpoint(start, end),
        outward_from_segment(start, end, centroid),
    ))
}

fn rectangle_edge_endpoints(
    sketch: &Sketch,
    points: &IndexMap<String, [f64; 2]>,
    rectangle_id: &EntityId,
    edge: RectangleEdge,
) -> Option<([f64; 2], [f64; 2])> {
    let rectangle = sketch.entities.iter().find_map(|entity| {
        let SketchEntity::Rectangle(rect) = entity else {
            return None;
        };
        (rect.base.id.as_str() == rectangle_id.as_str()).then_some(rect)
    })?;
    let edge_index = match edge {
        RectangleEdge::Width => 0,
        RectangleEdge::Height => 1,
    };
    let line_id = rectangle.edge_ids.get(edge_index)?;
    line_endpoints(sketch, points, line_id)
}

fn rectangle_edge_length(
    sketch: &Sketch,
    points: &IndexMap<String, [f64; 2]>,
    rectangle_id: &EntityId,
    edge: RectangleEdge,
) -> f64 {
    rectangle_edge_endpoints(sketch, points, rectangle_id, edge)
        .map(|(start, end)| segment_length(start, end))
        .unwrap_or(0.01)
}

fn line_length(sketch: &Sketch, points: &IndexMap<String, [f64; 2]>, line_id: &EntityId) -> f64 {
    line_endpoints(sketch, points, line_id)
        .map(|(start, end)| segment_length(start, end))
        .unwrap_or(0.01)
}

fn line_endpoints(
    sketch: &Sketch,
    points: &IndexMap<String, [f64; 2]>,
    line_id: &EntityId,
) -> Option<([f64; 2], [f64; 2])> {
    let line = find_line(sketch, line_id)?;
    let start = *points.get(line.start.as_str())?;
    let end = *points.get(line.end.as_str())?;
    Some((start, end))
}

fn find_line<'a>(sketch: &'a Sketch, line_id: &EntityId) -> Option<&'a LineEntity> {
    sketch.entities.iter().find_map(|entity| {
        let SketchEntity::Line(line) = entity else {
            return None;
        };
        (line.base.id.as_str() == line_id.as_str()).then_some(line)
    })
}

fn pair_line_anchor(
    sketch: &Sketch,
    points: &IndexMap<String, [f64; 2]>,
    line_a: &EntityId,
    line_b: &EntityId,
    centroid: [f64; 2],
) -> Option<[f64; 2]> {
    let (anchor_a, _) = line_anchor(sketch, points, line_a, centroid)?;
    let (anchor_b, _) = line_anchor(sketch, points, line_b, centroid)?;
    Some(midpoint(anchor_a, anchor_b))
}

fn perpendicular_symbol_anchor(
    sketch: &Sketch,
    points: &IndexMap<String, [f64; 2]>,
    line_a: &EntityId,
    line_b: &EntityId,
    centroid: [f64; 2],
) -> (Option<[f64; 2]>, Option<[f64; 2]>) {
    let Some((start_a, end_a)) = line_endpoints(sketch, points, line_a) else {
        return (None, None);
    };
    let anchor = pair_line_anchor(sketch, points, line_a, line_b, centroid);
    let dir = normalize_2d([end_a[0] - start_a[0], end_a[1] - start_a[1]]);
    (anchor, Some(dir))
}

fn coincident_anchor(
    sketch: &Sketch,
    points: &IndexMap<String, [f64; 2]>,
    a: &EntityRef,
    b: &EntityRef,
) -> Option<[f64; 2]> {
    let point_a = entity_ref_point(sketch, points, a)?;
    let point_b = entity_ref_point(sketch, points, b)?;
    Some(midpoint(point_a, point_b))
}

fn equal_anchor(
    sketch: &Sketch,
    points: &IndexMap<String, [f64; 2]>,
    values: &IndexMap<String, f64>,
    a: &EqualTarget,
    b: &EqualTarget,
    centroid: [f64; 2],
) -> Option<[f64; 2]> {
    let anchor_a = equal_target_anchor(sketch, points, values, a, centroid)?;
    let anchor_b = equal_target_anchor(sketch, points, values, b, centroid)?;
    Some(midpoint(anchor_a, anchor_b))
}

fn equal_target_anchor(
    sketch: &Sketch,
    points: &IndexMap<String, [f64; 2]>,
    values: &IndexMap<String, f64>,
    target: &EqualTarget,
    centroid: [f64; 2],
) -> Option<[f64; 2]> {
    match target {
        EqualTarget::LineLength(line) => {
            let (anchor, _) = line_anchor(sketch, points, line, centroid)?;
            Some(anchor)
        }
        EqualTarget::Radius(circle) => curve_anchor(sketch, points, circle, values, 0.25).ok()?,
    }
}

fn entity_ref_point(
    sketch: &Sketch,
    points: &IndexMap<String, [f64; 2]>,
    entity_ref: &EntityRef,
) -> Option<[f64; 2]> {
    match entity_ref {
        EntityRef::Entity(entity_id) => entity_point(sketch, points, entity_id),
        EntityRef::PointOnLine { line, end } => {
            let line = find_line(sketch, line)?;
            let point_id = match end {
                LineEnd::Start => line.start.as_str(),
                LineEnd::End => line.end.as_str(),
            };
            points.get(point_id).copied()
        }
    }
}

fn entity_point(
    sketch: &Sketch,
    points: &IndexMap<String, [f64; 2]>,
    entity_id: &EntityId,
) -> Option<[f64; 2]> {
    if let Some(point) = points.get(entity_id.as_str()).copied() {
        return Some(point);
    }
    let (start, end) = line_endpoints(sketch, points, entity_id)?;
    Some(midpoint(start, end))
}

fn append_coincident_symbol(workplane: &Workplane, center: [f64; 2], lines: &mut Vec<OverlayLine>) {
    let half = SYMBOL_SIZE_M * 0.5;
    let segments = [([-half, 0.0], [half, 0.0]), ([0.0, -half], [0.0, half])];
    for (start, end) in segments {
        lines.push(overlay_line(
            plane_to_world(workplane, &[center[0] + start[0], center[1] + start[1]]),
            plane_to_world(workplane, &[center[0] + end[0], center[1] + end[1]]),
            true,
        ));
    }
}

fn append_perpendicular_symbol(
    workplane: &Workplane,
    anchor: [f64; 2],
    line_dir: [f64; 2],
    lines: &mut Vec<OverlayLine>,
) {
    let perp = [-line_dir[1], line_dir[0]];
    let size = SYMBOL_SIZE_M;
    let corner = [
        anchor[0] + line_dir[0] * size,
        anchor[1] + line_dir[1] * size,
    ];
    let end = [corner[0] + perp[0] * size, corner[1] + perp[1] * size];
    lines.push(overlay_line(
        plane_to_world(workplane, &anchor),
        plane_to_world(workplane, &corner),
        true,
    ));
    lines.push(overlay_line(
        plane_to_world(workplane, &corner),
        plane_to_world(workplane, &end),
        true,
    ));
}

fn sketch_centroid(points: &IndexMap<String, [f64; 2]>) -> [f64; 2] {
    if points.is_empty() {
        return [0.0, 0.0];
    }
    let mut sum = [0.0, 0.0];
    for point in points.values() {
        sum[0] += point[0];
        sum[1] += point[1];
    }
    let count = points.len() as f64;
    [sum[0] / count, sum[1] / count]
}

fn midpoint(a: [f64; 2], b: [f64; 2]) -> [f64; 2] {
    [(a[0] + b[0]) * 0.5, (a[1] + b[1]) * 0.5]
}

fn segment_length(a: [f64; 2], b: [f64; 2]) -> f64 {
    let dx = b[0] - a[0];
    let dy = b[1] - a[1];
    (dx * dx + dy * dy).sqrt()
}

fn outward_from_segment(start: [f64; 2], end: [f64; 2], centroid: [f64; 2]) -> [f64; 2] {
    let mid = midpoint(start, end);
    let dir = normalize_2d([end[0] - start[0], end[1] - start[1]]);
    let perp_a = [-dir[1], dir[0]];
    let perp_b = [dir[1], -dir[0]];
    let to_mid = [mid[0] - centroid[0], mid[1] - centroid[1]];
    if dot_2d(perp_a, to_mid) >= dot_2d(perp_b, to_mid) {
        perp_a
    } else {
        perp_b
    }
}

fn normalize_2d(v: [f64; 2]) -> [f64; 2] {
    let len = (v[0] * v[0] + v[1] * v[1]).sqrt();
    if len <= f64::EPSILON {
        return [0.0, 1.0];
    }
    [v[0] / len, v[1] / len]
}

fn dot_2d(a: [f64; 2], b: [f64; 2]) -> f64 {
    a[0] * b[0] + a[1] * b[1]
}

fn offset_point(
    workplane: &Workplane,
    anchor: [f64; 2],
    outward: [f64; 2],
    distance: f64,
) -> [f32; 3] {
    let point = [
        anchor[0] + outward[0] * distance,
        anchor[1] + outward[1] * distance,
    ];
    plane_to_world(workplane, &point)
}

fn workplane_basis(workplane: &Workplane) -> ([f32; 3], [f32; 3]) {
    match workplane {
        Workplane::Global { plane } => match plane {
            GlobalPlane::XY => ([1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
            GlobalPlane::YZ => ([0.0, 1.0, 0.0], [0.0, 0.0, 1.0]),
            GlobalPlane::XZ => ([1.0, 0.0, 0.0], [0.0, 0.0, 1.0]),
        },
        Workplane::FaceRef { .. } | Workplane::DatumPlane { .. } => {
            ([1.0, 0.0, 0.0], [0.0, 1.0, 0.0])
        }
        Workplane::Custom { normal, x_axis, .. } => {
            let right = normalize3_f64(x_axis);
            let up = normalize_cross(normal, x_axis);
            (to_f32(right), to_f32(up))
        }
    }
}

fn normalize3_f64(v: &[f64; 3]) -> [f64; 3] {
    let len = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if len <= f64::EPSILON {
        return [1.0, 0.0, 0.0];
    }
    [v[0] / len, v[1] / len, v[2] / len]
}

fn to_f32(v: [f64; 3]) -> [f32; 3] {
    [v[0] as f32, v[1] as f32, v[2] as f32]
}

fn point_map(
    sketch: &Sketch,
    values: &IndexMap<String, f64>,
) -> Result<IndexMap<String, [f64; 2]>> {
    let mut points = IndexMap::new();
    for entity in &sketch.entities {
        let SketchEntity::Point(point) = entity else {
            continue;
        };
        let x = eval_coord(&point.x, values)?;
        let y = eval_coord(&point.y, values)?;
        points.insert(point.base.id.as_str().to_string(), [x, y]);
    }
    Ok(points)
}

fn eval_coord(coord: &Coord, values: &IndexMap<String, f64>) -> Result<f64> {
    match coord {
        Coord::Literal(value) => Ok(*value),
        Coord::Expr(expr) => eval_length_expr(expr.as_str(), values),
    }
}

fn append_circle_lines(
    workplane: &Workplane,
    center: &[f64; 2],
    radius: f64,
    construction: bool,
    sketch_id: &str,
    entity_id: &str,
    lines: &mut Vec<OverlayLine>,
) {
    let mut previous = None;
    for segment in 0..=CIRCLE_SEGMENTS {
        let angle = (segment as f64 / CIRCLE_SEGMENTS as f64) * std::f64::consts::TAU;
        let point = [
            center[0] + radius * angle.cos(),
            center[1] + radius * angle.sin(),
        ];
        if let Some(prev) = previous {
            lines.push(pickable_overlay_line(
                plane_to_world(workplane, &prev),
                plane_to_world(workplane, &point),
                construction,
                sketch_id,
                entity_id,
                "circle",
                Some(segment - 1),
            ));
        }
        previous = Some(point);
    }
}

fn plane_to_world(workplane: &Workplane, point: &[f64; 2]) -> [f32; 3] {
    let [u, v] = *point;
    let world = match workplane {
        Workplane::Global { plane } => match plane {
            GlobalPlane::XY => [u, v, 0.0],
            GlobalPlane::YZ => [0.0, u, v],
            GlobalPlane::XZ => [u, 0.0, v],
        },
        Workplane::FaceRef { .. } | Workplane::DatumPlane { .. } => [u, v, 0.0],
        Workplane::Custom {
            origin,
            normal,
            x_axis,
        } => {
            let y_axis = normalize_cross(normal, x_axis);
            [
                origin[0] + x_axis[0] * u + y_axis[0] * v,
                origin[1] + x_axis[1] * u + y_axis[1] * v,
                origin[2] + x_axis[2] * u + y_axis[2] * v,
            ]
        }
    };
    [world[0] as f32, world[1] as f32, world[2] as f32]
}

fn normalize_cross(a: &[f64; 3], b: &[f64; 3]) -> [f64; 3] {
    let cross = [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ];
    let len = (cross[0] * cross[0] + cross[1] * cross[1] + cross[2] * cross[2]).sqrt();
    if len <= f64::EPSILON {
        return [0.0, 1.0, 0.0];
    }
    [cross[0] / len, cross[1] / len, cross[2] / len]
}

#[cfg(test)]
mod tests {
    use super::*;
    use opencad_feature::{apply_parameters, bracket_with_hole};
    use opencad_graph::bracket_parameters;

    #[test]
    fn bracket_overlay_contains_sketch_lines() {
        let mut model = bracket_with_hole().expect("model");
        let params = bracket_parameters();
        apply_parameters(&mut model, &params).expect("apply");
        let values = opencad_graph::evaluate_param_graph(&params).expect("eval");
        let sketches: Vec<Sketch> = model.sketches.values().cloned().collect();
        let overlay = build_sketch_overlay(&sketches, &values).expect("overlay");
        assert!(!overlay.lines.is_empty());
        assert!(!overlay.model_line_vertices().is_empty());
        assert!(overlay.lines.iter().all(|line| line.sketch_id.is_some()));
        assert!(overlay.lines.iter().all(|line| line.entity_id.is_some()));
        assert!(overlay.lines.iter().any(|line| {
            line.sketch_id.as_deref() == Some("sketch:base")
                && line.entity_id.as_deref() == Some("ent:e0")
        }));
        let line_index = overlay
            .lines
            .iter()
            .position(|line| line.entity_id.as_deref() == Some("ent:e0"))
            .expect("ent:e0");
        let mapped = overlay.pickable_line_at(line_index).expect("mapped");
        assert_eq!(mapped.sketch_id, "sketch:base");
        assert_eq!(mapped.entity_id, "ent:e0");
        assert_eq!(mapped.entity_kind, "line");
    }

    #[test]
    fn hole_circle_overlay_segments_share_entity_id() {
        let mut model = bracket_with_hole().expect("model");
        let params = bracket_parameters();
        apply_parameters(&mut model, &params).expect("apply");
        let values = opencad_graph::evaluate_param_graph(&params).expect("eval");
        let sketches: Vec<Sketch> = model.sketches.values().cloned().collect();
        let overlay = build_sketch_overlay(&sketches, &values).expect("overlay");
        let circle_segments: Vec<_> = overlay
            .lines
            .iter()
            .filter(|line| line.entity_id.as_deref() == Some("ent:hole_circle"))
            .collect();
        assert_eq!(circle_segments.len(), 32);
        assert!(circle_segments
            .iter()
            .all(|line| line.sketch_id.as_deref() == Some("sketch:hole")));
        assert!(circle_segments[0].segment_index == Some(0));
        let mapped = overlay
            .pickable_line_at(
                overlay
                    .lines
                    .iter()
                    .position(|line| line.entity_id.as_deref() == Some("ent:hole_circle"))
                    .expect("circle segment"),
            )
            .expect("mapped circle");
        assert_eq!(mapped.entity_kind, "circle");
        assert_eq!(mapped.segment_index, Some(0));
    }

    #[test]
    fn bracket_overlay_contains_constraint_labels() {
        let mut model = bracket_with_hole().expect("model");
        let params = bracket_parameters();
        apply_parameters(&mut model, &params).expect("apply");
        let values = opencad_graph::evaluate_param_graph(&params).expect("eval");
        let sketches: Vec<Sketch> = model.sketches.values().cloned().collect();
        let overlay = build_sketch_overlay(&sketches, &values).expect("overlay");
        assert!(!overlay.labels.is_empty());
        assert!(overlay.labels.iter().any(|label| label.text.contains("mm")));
        let scale = label_scale_for_bounds(0.1);
        assert!(!overlay.label_line_vertices(scale).is_empty());
    }

    #[test]
    fn billboard_labels_follow_camera_basis() {
        use crate::camera::OrbitCamera;

        let label = OverlayLabel {
            position: [0.04, 0.03, 0.0],
            text: "80 mm".to_string(),
            right: [1.0, 0.0, 0.0],
            up: [0.0, 1.0, 0.0],
        };
        let overlay = SketchOverlay {
            labels: vec![label],
            ..Default::default()
        };
        let scale = 0.001;
        let plane_fixed = overlay.label_line_vertices(scale);
        let camera_a = OrbitCamera {
            target: [0.04, 0.03, 0.0],
            distance: 0.2,
            yaw_rad: 0.2,
            pitch_rad: 0.3,
            fov_y_deg: 45.0,
            aspect: 1.0,
        };
        let camera_b = OrbitCamera {
            yaw_rad: 1.4,
            pitch_rad: -0.6,
            ..camera_a
        };
        let (right_a, up_a) = camera_a.billboard_basis();
        let (right_b, up_b) = camera_b.billboard_basis();
        let billboard_a = overlay.label_line_vertices_billboard(scale, right_a, up_a, None);
        let billboard_b = overlay.label_line_vertices_billboard(scale, right_b, up_b, None);
        assert_ne!(plane_fixed, billboard_a);
        assert_ne!(billboard_a, billboard_b);
    }

    #[test]
    fn label_depth_bias_moves_vertices_toward_camera() {
        let mut vertices = vec![[0.0, 0.0, 0.0], [0.01, 0.0, 0.0]];
        bias_vertices_toward_camera(&mut vertices, [0.0, 0.0, 1.0], 0.001);
        assert!((vertices[0][2] - 0.001).abs() < 1e-6);
        assert!(vertices[1][2] > 0.0);
    }

    #[test]
    fn geometric_constraint_symbols_are_generated() {
        use opencad_core::{ConstraintId, EntityId, SketchId};
        use opencad_sketch::constraint::{Constraint, EntityRef, LineEnd};
        use opencad_sketch::entity::{Coord, EntityBase, LineEntity, PointEntity, SketchEntity};

        let mut sketch = Sketch::new(
            SketchId::new("sketch:symbols").expect("id"),
            "Symbols",
            Workplane::xy(),
        );
        for (id, x, y) in [
            ("ent:p0", 0.0, 0.0),
            ("ent:p1", 0.04, 0.0),
            ("ent:p2", 0.0, 0.03),
        ] {
            sketch
                .add_entity(SketchEntity::Point(PointEntity {
                    base: EntityBase {
                        id: EntityId::new(id).expect("id"),
                        construction: false,
                    },
                    x: Coord::literal(x),
                    y: Coord::literal(y),
                }))
                .expect("point");
        }
        for (id, start, end) in [
            ("ent:l0", "ent:p0", "ent:p1"),
            ("ent:l1", "ent:p0", "ent:p2"),
        ] {
            sketch
                .add_entity(SketchEntity::Line(LineEntity {
                    base: EntityBase {
                        id: EntityId::new(id).expect("id"),
                        construction: false,
                    },
                    start: EntityId::new(start).expect("id"),
                    end: EntityId::new(end).expect("id"),
                }))
                .expect("line");
        }
        sketch
            .add_constraint(Constraint::Parallel {
                id: ConstraintId::new("con:parallel").expect("id"),
                line_a: EntityId::new("ent:l0").expect("id"),
                line_b: EntityId::new("ent:l1").expect("id"),
            })
            .expect("parallel");
        sketch
            .add_constraint(Constraint::Coincident {
                id: ConstraintId::new("con:coincident").expect("id"),
                a: EntityRef::Entity(EntityId::new("ent:p0").expect("id")),
                b: EntityRef::PointOnLine {
                    line: EntityId::new("ent:l0").expect("id"),
                    end: LineEnd::Start,
                },
            })
            .expect("coincident");
        sketch
            .add_constraint(Constraint::Perpendicular {
                id: ConstraintId::new("con:perpendicular").expect("id"),
                line_a: EntityId::new("ent:l0").expect("id"),
                line_b: EntityId::new("ent:l1").expect("id"),
            })
            .expect("perpendicular");

        let values = IndexMap::new();
        let overlay = build_sketch_overlay(&[sketch], &values).expect("overlay");
        assert!(overlay.labels.iter().any(|label| label.text == "//"));
        assert!(!overlay.symbol_lines.is_empty());
        let scale = label_scale_for_bounds(0.1);
        assert!(!overlay.label_line_vertices(scale).is_empty());
    }

    /// A slot whose left end stores angles and whose right end follows its points.
    fn slot() -> Sketch {
        let entities = serde_json::json!({
            "id": "sketch:slot", "name": "Slot", "workplane": {"type": "global", "plane": "XZ"},
            "entities": [
                {"type": "point", "id": "ent:l", "x": 0.0, "y": 0.0}, {"type": "point", "id": "ent:r", "x": 0.03, "y": 0.0},
                {"type": "point", "id": "ent:a", "x": 0.0, "y": -0.01}, {"type": "point", "id": "ent:b", "x": 0.03, "y": -0.01},
                {"type": "point", "id": "ent:c", "x": 0.03, "y": 0.01}, {"type": "point", "id": "ent:d", "x": 0.0, "y": 0.01},
                {"type": "line", "id": "ent:low", "start": "ent:a", "end": "ent:b"},
                {"type": "arc", "id": "ent:right", "center": "ent:r", "radius": 0.01, "start_point": "ent:b", "end_point": "ent:c"},
                {"type": "line", "id": "ent:top", "start": "ent:c", "end": "ent:d"},
                {"type": "arc", "id": "ent:left", "center": "ent:l", "radius": "10 mm", "start_angle": "90 deg", "end_angle": "270 deg", "start_point": "ent:d", "end_point": "ent:a"}
            ],
            "constraints": [
                {"type": "radius", "id": "con:r", "target": "ent:right", "expr": "10 mm"},
                {"type": "diameter", "id": "con:d", "target": "ent:left", "expr": "20 mm"},
                {"type": "equal", "id": "con:e", "a": {"radius": "ent:left"}, "b": {"radius": "ent:right"}}
            ]
        });
        serde_json::from_value(entities).expect("slot")
    }

    #[test]
    fn arcs_are_drawn_and_picked_whole() {
        let overlay = build_sketch_overlay(&[slot()], &IndexMap::new()).expect("overlay");
        // Two sides and half of a 32-sided circle at each end, in one closed chain.
        assert_eq!(overlay.lines.len(), 2 + 16 + 16);
        for (index, line) in overlay.lines.iter().enumerate() {
            let next = &overlay.lines[(index + 1) % overlay.lines.len()];
            assert_eq!(line.end, next.start);
        }
        for (id, center, side) in [("ent:right", 0.03_f32, 1.0_f32), ("ent:left", 0.0, -1.0)] {
            let own = overlay.lines.iter().enumerate();
            let own: Vec<_> = own
                .filter(|(_, l)| l.entity_id.as_deref() == Some(id))
                .collect();
            assert_eq!(own.len(), 16);
            for (segment, (index, line)) in own.into_iter().enumerate() {
                let [x, y, z] = line.end;
                assert!(((x - center).hypot(z) - 0.01).abs() < 1e-7 && y == 0.0);
                assert!((x - center) * side > -1e-7);
                let picked = overlay.pickable_line_at(index).expect("pick");
                assert_eq!(
                    (picked.entity_kind, picked.segment_index),
                    ("arc", Some(segment))
                );
            }
        }
    }

    #[test]
    fn labels_are_small_beside_the_part() {
        for diagonal in [0.001_f32, 0.1, 5.0] {
            let mut lines = Vec::new();
            let scale = label_scale_for_bounds(diagonal);
            let axes = ([1.0, 0.0, 0.0], [0.0, 1.0, 0.0]);
            append_text_lines("R10.0 mm", [0.0; 3], axes.0, axes.1, scale, &mut lines);
            let largest = |axis: usize| lines.iter().map(|p| p[axis]).fold(0.0, f32::max);
            assert!((largest(1) / diagonal - 0.03).abs() < 1e-5);
            assert!(largest(0) < diagonal * 0.25);
        }
    }

    #[test]
    fn ellipses_and_cubic_curves_are_drawn_closed() {
        let sketch: Sketch = serde_json::from_value(serde_json::json!({
            "id": "sketch:curves", "name": "Curves", "workplane": {"type": "global", "plane": "YZ"},
            "entities": [
                {"type": "point", "id": "ent:m", "x": 0.01, "y": 0.02},
                {"type": "ellipse", "id": "ent:ellipse", "center": "ent:m", "major_radius": "30 mm", "minor_radius": "10 mm", "axis_angle": "90 deg"},
                {"type": "point", "id": "ent:a", "x": 0.0, "y": 0.0}, {"type": "point", "id": "ent:b", "x": 0.04, "y": 0.0},
                {"type": "point", "id": "ent:c", "x": 0.0, "y": 0.04},
                {"type": "cubic_bezier", "id": "ent:cubic", "construction": true, "control_points": ["ent:a", "ent:b", "ent:c", "ent:a"]}
            ],
            "constraints": []
        }))
        .expect("curves");
        let overlay = build_sketch_overlay(&[sketch], &IndexMap::new()).expect("overlay");
        let path = |id: &str| -> Vec<&OverlayLine> {
            let lines = overlay.lines.iter();
            let path: Vec<_> = lines
                .filter(|l| l.entity_id.as_deref() == Some(id))
                .collect();
            assert_eq!(path.len(), CIRCLE_SEGMENTS);
            assert!(path.windows(2).all(|pair| pair[0].end == pair[1].start));
            assert_eq!(path[0].start, path[CIRCLE_SEGMENTS - 1].end);
            assert!(path.iter().all(|l| l.start[0] == 0.0));
            path
        };
        // Turned by 90 degrees, the long axis is upright.
        for line in path("ent:ellipse") {
            let (across, along) = (line.start[1] - 0.01, line.start[2] - 0.02);
            assert!(((along / 0.03).powi(2) + (across / 0.01).powi(2) - 1.0).abs() < 1e-5);
            assert_eq!(
                (line.entity_kind, line.construction),
                (Some("ellipse"), false)
            );
        }
        let cubic = path("ent:cubic");
        // Halfway, a cubic is at (first + 3 second + 3 third + last) / 8.
        let middle = cubic[CIRCLE_SEGMENTS / 2].start;
        assert!((middle[1] - 0.015).abs() < 1e-7 && (middle[2] - 0.015).abs() < 1e-7);
        assert_eq!(
            (cubic[0].entity_kind, cubic[0].construction),
            (Some("cubic_bezier"), true)
        );
    }

    #[test]
    fn arcs_show_their_dimensions() {
        let overlay = build_sketch_overlay(&[slot()], &IndexMap::new()).expect("overlay");
        let at = |text: &str| {
            let label = overlay.labels.iter().find(|label| label.text == text);
            label.expect("label").position
        };
        // Inside the arc, halfway to its middle.
        let half = 0.01 * 0.35 * std::f32::consts::SQRT_2;
        for (text, x) in [("R10.0 mm", 0.03 + half), ("D20.0 mm", -half)] {
            let position = at(text);
            assert!(
                (position[0] - x).abs() < 1e-6 && position[2].abs() < 1e-6,
                "{position:?}"
            );
        }
        assert!((at("=")[0] - 0.015).abs() < 0.002);
    }
}
