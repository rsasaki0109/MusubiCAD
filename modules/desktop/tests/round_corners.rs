//! ADR-133: rounded sketch corners (integration test: requires OCCT).
use opencad_core::{DocumentId, DocumentMetadata};
use opencad_desktop::sweep_creation::*;
use opencad_desktop::{
    editor::{feature_tree, verify_editor_document_native},
    sketch_creation::*,
    sketch_editor::*,
};
use opencad_file::{DocumentHistory, OcadDocument};
use opencad_graph::ParameterEntry;
use opencad_kernel_occt::OcctGeometryKernel;
use opencad_sketch::{GlobalPlane, SketchEntity, SolveState};
use serde_json::{json, Value};
use std::f64::consts::PI;

struct Part {
    doc: OcadDocument,
    history: DocumentHistory,
    kernel: OcctGeometryKernel,
    sketch: String,
    owner: String,
}

impl Part {
    fn new() -> Self {
        let mut part = Self {
            doc: OcadDocument::new(DocumentMetadata::new(
                DocumentId::new("doc:rounded").unwrap(),
                "Rounded",
            )),
            history: DocumentHistory::default(),
            kernel: OcctGeometryKernel::new(),
            sketch: String::new(),
            owner: String::new(),
        };
        part.add_sketch(GlobalPlane::XY);
        part
    }

    fn add_sketch(&mut self, plane: GlobalPlane) {
        let state = sketch_creation_state_with_kernel(&self.doc, &self.kernel).unwrap();
        let create = SketchCreate {
            document_id: state.document_id,
            revision: state.revision,
            sketch_id: state.suggested_sketch_id,
            feature_id: state.suggested_feature_id,
            name: "Outline".into(),
            plane: Some(plane),
            datum_plane: None,
        };
        apply_sketch_create_with_kernel(&mut self.doc, &create, &mut self.history, &self.kernel)
            .unwrap();
        (self.sketch, self.owner) = (create.sketch_id, create.feature_id);
    }

    fn draw(&mut self, operations: Value) -> Result<(), String> {
        let edit: SketchEdit = serde_json::from_value(json!({
            "document_id": "doc:rounded",
            "revision": feature_tree(&self.doc).unwrap().revision,
            "sketch_id": self.sketch,
            "operations": operations,
        }))
        .unwrap();
        apply_sketch_edit_with_kernel(&mut self.doc, &edit, &mut self.history, &self.kernel)
            .map(|_| ())
            .map_err(|error| error.to_string())
    }

    fn row(&self) -> SketchEditorRow {
        let state = sketch_editor_state_with_kernel(&self.doc, &self.kernel).unwrap();
        let mut rows = state.sketches.into_iter();
        rows.find(|r| r.source.id.as_str() == self.sketch).unwrap()
    }

    fn round(&mut self, corner: &str, radius: &str) -> Result<(), String> {
        let id = self.row().corner_targets.suggested_id;
        self.draw(
            json!([{"operation": "round_corner", "id": id, "corner": corner, "radius": radius}]),
        )
    }

    fn extruded(&self) -> OcadDocument {
        let mut solid = self.doc.clone();
        let extrude = serde_json::from_value(
            json!({"operations": [{"type": "add_feature", "position": {"at": "end"}, "node": {
            "id": "feature:body", "name": "Body", "definition": {
                "type": "extrude", "sketch_feature": self.owner, "profile_ref": format!("{}/profile:outer", self.sketch),
                "extent": {"type": "distance", "length": {"value_si": 0.01}}, "operation": "new_body"}}}]}),
        );
        opencad_file::apply_patch_to_document(&mut solid, &extrude.unwrap()).unwrap();
        solid
    }

    /// Area of the outline in mm², measured on a 10 mm solid.
    fn area(&self) -> f64 {
        let solid = verify_editor_document_native(&self.extruded()).unwrap();
        solid.volume_m3.unwrap() * 1e8
    }

    fn set(&mut self, name: &str, expr: &str) {
        let id = format!("param:{name}");
        self.doc.parameters.set_expr(&id, expr).unwrap();
    }
}

fn near(value: f64, wanted: f64) {
    assert!(
        (value / wanted - 1.).abs() < 1e-6,
        "{value} instead of {wanted}"
    );
}
/// What a rounded square corner takes away.
fn lost(radius: f64) -> f64 {
    (1. - PI / 4.) * radius * radius
}
fn point(id: &str, x: f64, y: f64) -> Value {
    json!({"operation": "point", "id": id, "x": format!("{x} mm"), "y": format!("{y} mm"), "create": true})
}
fn line(id: &str, start: &str, end: &str) -> Value {
    json!({"operation": "line", "id": id, "start": start, "end": end, "construction": false})
}
fn rectangle() -> Value {
    json!([{"operation": "rectangle", "id": "ent:r", "x1": "0 mm", "y1": "0 mm", "x2": "40 mm", "y2": "20 mm", "construction": false}])
}

#[test]
fn a_drawn_rectangle_gets_round_corners() {
    let mut part = Part::new();
    part.draw(rectangle()).unwrap();
    let corners = part.row().corner_targets.points;
    assert_eq!(corners.len(), 4);
    let before = part.doc.clone();
    for (n, corner) in corners.iter().enumerate() {
        part.round(corner, "5 mm").unwrap();
        near(part.area(), 800. - (n + 1) as f64 * lost(5.));
    }
    let row = part.row();
    assert!(row.corner_targets.points.is_empty());
    // Nothing measured the sides, so they are shortened: 4 lines, 4 arcs with 3 points each.
    assert_eq!(row.source.entities.len(), 20);
    assert!(!row
        .source
        .entities
        .iter()
        .any(SketchEntity::is_construction));
    for _ in 0..4 {
        part.history.undo(&mut part.doc).unwrap();
    }
    assert_eq!(part.doc.sketches, before.sketches);
}

#[test]
fn dimensions_keep_driving_a_rounded_rectangle() {
    let mut part = Part::new();
    for (name, expr) in [("width", "40 mm"), ("height", "20 mm"), ("bend", "5 mm")] {
        let entry = ParameterEntry::new(format!("param:{name}"), name, expr);
        part.doc.parameters.add_parameter(entry).unwrap();
    }
    part.draw(json!([
        point("ent:p0", 0., 0.), point("ent:p1", 38., 1.), point("ent:p2", 41., 21.), point("ent:p3", 0., 19.),
        line("ent:e0", "ent:p0", "ent:p1"), line("ent:e1", "ent:p1", "ent:p2"),
        line("ent:e2", "ent:p2", "ent:p3"), line("ent:e3", "ent:p3", "ent:p0"),
        {"operation": "horizontal", "id": "con:h0", "line": "ent:e0"},
        {"operation": "horizontal", "id": "con:h2", "line": "ent:e2"},
        {"operation": "vertical", "id": "con:v1", "line": "ent:e1"},
        {"operation": "vertical", "id": "con:v3", "line": "ent:e3"},
        {"operation": "distance", "id": "con:w", "a": "ent:p0", "b": "ent:p1", "expr": "width"},
        {"operation": "distance", "id": "con:h", "a": "ent:p1", "b": "ent:p2", "expr": "height"},
    ]))
    .unwrap();
    assert_eq!(part.row().solved.solve_state, SolveState::FullyConstrained);
    for corner in ["ent:p0", "ent:p1", "ent:p2", "ent:p3"] {
        assert!(part.row().corner_targets.points.contains(&corner.into()));
        part.round(corner, "bend").unwrap();
        assert_eq!(part.row().solved.solve_state, SolveState::FullyConstrained);
    }
    let area = |w: f64, h: f64, r: f64| w * h - 4. * lost(r);
    near(part.area(), area(40., 20., 5.));
    // The arcs stay in their corners when the sides pass over their old places.
    for (width, height, bend) in [
        (120., 20., 5.),
        (12., 90., 5.),
        (40., 11., 2.),
        (300., 200., 60.),
    ] {
        for (name, value) in [("width", width), ("height", height), ("bend", bend)] {
            part.set(name, &format!("{value} mm"));
        }
        near(part.area(), area(width, height, bend));
    }
}

#[test]
fn slanted_corners_have_the_exact_area_and_smooth_ends() {
    // A triangle with 60 degree corners, side 60 mm, in both drawing directions.
    for turned in [false, true] {
        let mut part = Part::new();
        let mut ends = ["ent:a", "ent:b", "ent:c"];
        if turned {
            ends.reverse();
        }
        part.draw(json!([
            point("ent:a", 5., 5.),
            point("ent:b", 65., 5.),
            point("ent:c", 35., 5. + 60. * 0.75_f64.sqrt()),
            line("ent:ab", ends[0], ends[1]),
            line("ent:bc", ends[1], ends[2]),
            line("ent:ca", ends[2], ends[0]),
        ]))
        .unwrap();
        let full = 0.75_f64.sqrt() / 2. * 3600.;
        near(part.area(), full);
        for (n, corner) in ["ent:b", "ent:a", "ent:c"].into_iter().enumerate() {
            part.round(corner, "8 mm").unwrap();
            // Two right triangles between the corner and the arc, less a third of a disc.
            let cut = 64. * (3_f64.sqrt() - PI / 3.);
            near(part.area(), full - (n + 1) as f64 * cut);
        }
    }
}

#[test]
fn a_bent_path_becomes_a_pipe() {
    let mut part = Part::new();
    let circle = json!({"operation": "circle", "id": "ent:c", "center": "ent:m", "radius": "5 mm", "construction": false, "create": true});
    part.draw(json!([point("ent:m", 0., 0.), circle])).unwrap();
    let (section, section_owner) = (part.sketch.clone(), part.owner.clone());
    part.add_sketch(GlobalPlane::XZ);
    part.draw(json!([
        point("ent:a", 0., 0.),
        point("ent:b", 0., 50.),
        point("ent:c", 60., 50.),
        line("ent:up", "ent:a", "ent:b"),
        line("ent:across", "ent:b", "ent:c"),
    ]))
    .unwrap();
    part.round("ent:b", "20 mm").unwrap();
    let state = sweep_creation_state_with_kernel(&part.doc, &part.kernel).unwrap();
    let create = SweepCreate {
        document_id: state.document_id,
        revision: state.revision,
        sketch_feature: section_owner,
        profile_ref: format!("{section}/profile:outer"),
        path_sketch_feature: part.owner.clone(),
        mode: state.modes[0],
        name: "Pipe".into(),
    };
    let plan = plan_sweep_create_with_kernel(&part.doc, &create, &part.kernel).unwrap();
    near(plan.volume_m3 * 1e9, PI * 25. * (30. + 10. * PI + 40.));
}

#[test]
fn corners_that_cannot_be_rounded_refuse_without_changes() {
    let mut part = Part::new();
    part.draw(rectangle()).unwrap();
    let corner = part.row().corner_targets.points[0].clone();
    let before = part.doc.clone();
    for (at, radius, reason) in [
        (corner.as_str(), "20 mm", "allows less than 19.999 mm"),
        (corner.as_str(), "0 mm", "must be positive"),
        (corner.as_str(), "5", "explicit units"),
        ("ent:none", "5 mm", "is not a corner"),
    ] {
        let error = part.round(at, radius).unwrap_err();
        assert!(error.contains(reason), "{error}");
    }
    let form =
        json!({"operation": "round_corner", "id": "ent:x", "corner": corner, "radius": "5 mm"});
    let error = part
        .draw(json!([form, point("ent:q", 1., 1.)]))
        .unwrap_err();
    assert!(error.contains("sole"), "{error}");
    assert_eq!(part.doc, before);

    // An outline that a feature uses keeps its lines.
    part.doc = part.extruded();
    let error = part.round(&corner, "5 mm").unwrap_err();
    assert!(
        error.contains("'feature:body' already uses this outline"),
        "{error}"
    );

    // One straight line in two pieces, and points moved by a parameter.
    let mut part = Part::new();
    let entry = ParameterEntry::new("param:width", "width", "30 mm");
    part.doc.parameters.add_parameter(entry).unwrap();
    part.draw(json!([
        point("ent:a", 0., 0.), point("ent:b", 10., 0.), point("ent:c", 25., 0.),
        {"operation": "point", "id": "ent:d", "x": "width", "y": "20 mm", "create": true},
        line("ent:ab", "ent:a", "ent:b"), line("ent:bc", "ent:b", "ent:c"), line("ent:cd", "ent:c", "ent:d"),
    ]))
    .unwrap();
    for (at, reason) in [
        ("ent:b", "no corner to round"),
        ("ent:c", "follow parameters"),
    ] {
        let error = part.round(at, "2 mm").unwrap_err();
        assert!(error.contains(reason), "{error}");
    }
}

/// What rounding a corner of `angle` degrees takes away.
fn lost_at(angle: f64, radius: f64) -> f64 {
    let angle = angle.to_radians();
    (1. / (angle / 2.).tan() - (PI - angle) / 2.) * radius * radius
}

/// ADR-142: a parallelogram of 60 mm by 40 mm whose lean, width and radius are parameters.
#[test]
fn round_corners_turn_with_an_angle() {
    let mut part = Part::new();
    for (name, value) in [
        ("lean_angle", "80 deg"),
        ("width", "60 mm"),
        ("round", "5 mm"),
    ] {
        let entry = ParameterEntry::new(format!("param:{name}"), name, value);
        part.doc.parameters.add_parameter(entry).unwrap();
    }
    part.draw(json!([
        point("ent:a", 0., 0.), point("ent:b", 60., 0.), point("ent:c", 67., 39.), point("ent:d", 7., 39.),
        line("ent:ab", "ent:a", "ent:b"), line("ent:bc", "ent:b", "ent:c"),
        line("ent:cd", "ent:c", "ent:d"), line("ent:da", "ent:d", "ent:a"),
        {"operation": "horizontal", "id": "con:level", "line": "ent:ab"},
        {"operation": "parallel", "id": "con:cd", "a": "ent:ab", "b": "ent:cd"},
        {"operation": "parallel", "id": "con:da", "a": "ent:bc", "b": "ent:da"},
        {"operation": "distance", "id": "con:w", "a": "ent:a", "b": "ent:b", "expr": "width"},
        {"operation": "distance", "id": "con:s", "a": "ent:b", "b": "ent:c", "expr": "40 mm"},
    ]))
    .unwrap();
    part.draw(json!([{"operation": "angle", "id": "con:lean", "a": "ent:ab", "b": "ent:da", "expr": "lean_angle"}]))
        .unwrap();
    for (count, corner) in [(1, "ent:a"), (2, "ent:b"), (3, "ent:c"), (4, "ent:d")] {
        part.round(corner, "round").unwrap();
        assert_eq!(part.row().solved.solve_state, SolveState::FullyConstrained);
        for lean in [80_f64, 90., 60., 40., 120., 140.] {
            for (width, round) in [(60_f64, 5_f64), (90., 5.), (35., 2.), (60., 0.5)] {
                let drawn = part.doc.clone();
                part.set("lean_angle", &format!("{lean} deg"));
                part.set("width", &format!("{width} mm"));
                part.set("round", &format!("{round} mm"));
                let sharp = width * 40. * lean.to_radians().sin();
                let angle = |i: i32| if i % 2 == 0 { lean } else { 180. - lean };
                let lost: f64 = (0..count).map(|i| lost_at(angle(i), round)).sum();
                near(part.area(), sharp - lost);
                part.doc = drawn;
            }
        }
    }
}

/// The third side sets the angles of a triangle.
#[test]
fn round_corners_turn_with_a_length() {
    let mut part = Part::new();
    let entry = ParameterEntry::new("param:side", "side", "50 mm");
    part.doc.parameters.add_parameter(entry).unwrap();
    let size = |id: &str, a: &str, b: &str, expr: &str| json!({"operation": "distance", "id": id, "a": a, "b": b, "expr": expr});
    part.draw(json!([
        point("ent:a", 0., 0.), point("ent:b", 40., 0.), point("ent:c", 0., 30.),
        line("ent:ab", "ent:a", "ent:b"), line("ent:bc", "ent:b", "ent:c"), line("ent:ca", "ent:c", "ent:a"),
        {"operation": "horizontal", "id": "con:level", "line": "ent:ab"},
        size("con:ab", "ent:a", "ent:b", "40 mm"), size("con:ca", "ent:c", "ent:a", "30 mm"),
        size("con:bc", "ent:b", "ent:c", "side"),
    ]))
    .unwrap();
    for corner in ["ent:a", "ent:b", "ent:c"] {
        part.round(corner, "3 mm").unwrap();
    }
    // The arcs have no stored angles, also after saving.
    let folder = tempfile::tempdir().unwrap();
    for name in ["triangle.ocad", "triangle.ocad.d"] {
        let path = folder.path().join(name);
        opencad_file::write_ocad(&path, &part.doc).unwrap();
        let read = opencad_file::read_ocad(&path).unwrap();
        assert_eq!(read.sketches, part.doc.sketches);
        let arcs = serde_json::to_value(&read.sketches[0].entities).unwrap();
        let arcs = arcs
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| e["type"] == "arc");
        assert_eq!(
            arcs.filter(|a| a.get("start_angle").is_none() && a.get("end_angle").is_none())
                .count(),
            3
        );
    }
    for side in [50_f64, 60., 35., 20.] {
        part.set("side", &format!("{side} mm"));
        let degrees =
            |a: f64, b: f64, c: f64| ((a * a + b * b - c * c) / (2. * a * b)).acos().to_degrees();
        let angles = [
            degrees(40., 30., side),
            degrees(40., side, 30.),
            degrees(30., side, 40.),
        ];
        let sharp = 600. * angles[0].to_radians().sin();
        near(
            part.area(),
            sharp - angles.iter().map(|a| lost_at(*a, 3.)).sum::<f64>(),
        );
    }
}

#[test]
fn arcs_with_one_angle_or_no_ends_are_refused() {
    let mut part = Part::new();
    part.draw(json!([
        point("ent:a", 0., 0.),
        point("ent:b", 40., 0.),
        point("ent:c", 20., 30.),
        line("ent:ab", "ent:a", "ent:b"),
        line("ent:bc", "ent:b", "ent:c"),
        line("ent:ca", "ent:c", "ent:a"),
    ]))
    .unwrap();
    part.round("ent:c", "4 mm").unwrap();
    let stored = serde_json::to_value(&part.doc.sketches[0]).unwrap();
    let arc = stored["entities"]
        .as_array()
        .unwrap()
        .iter()
        .position(|e| e["type"] == "arc")
        .unwrap();
    for (field, value) in [
        ("start_angle", json!(0.5)),
        ("end_angle", json!(0.5)),
        ("start_point", Value::Null),
    ] {
        let mut wrong = stored.clone();
        wrong["entities"][arc][field] = value;
        part.doc.sketches[0] = serde_json::from_value(wrong).unwrap();
        let error = verify_editor_document_native(&part.doc).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("or neither and two different end points"),
            "{error}"
        );
    }
}

/// An arc without angles keeps following its ends after a trim.
#[test]
fn a_trimmed_arc_follows_its_new_end() {
    let mut part = Part::new();
    part.draw(json!([
        point("ent:m", 0., 0.), point("ent:s", 10., 0.), point("ent:e", 0., 10.),
        point("ent:p", 0., 0.5), point("ent:q", 20., 20.5),
        {"operation": "line", "id": "ent:cut", "start": "ent:p", "end": "ent:q", "construction": true},
    ]))
    .unwrap();
    let arc = json!({"type": "arc", "id": "ent:arc", "construction": true, "center": "ent:m", "radius": 0.01, "start_point": "ent:s", "end_point": "ent:e"});
    let add = json!({"operations": [{"type": "add_sketch_entity", "sketch_id": part.sketch, "entity": arc}]});
    opencad_file::apply_patch_to_document(&mut part.doc, &serde_json::from_value(add).unwrap())
        .unwrap();
    part.draw(json!([{"operation": "curve_edit", "target_id": "ent:arc", "cutter_id": "ent:cut", "mode": "trim", "end": "end", "intersection_index": 0, "new_point_id": "ent:new"}]))
        .unwrap();
    let row = part.row();
    let Some(SketchEntity::Arc(stored)) = row.source.find_entity("ent:arc") else {
        panic!("arc")
    };
    assert!(stored.start_angle.is_none() && stored.end_angle.is_none());
    assert_eq!(stored.end_point.as_ref().unwrap().as_str(), "ent:new");
    let (start, end) = opencad_sketch::solve::arc_angles(&row.solved, stored).unwrap();
    // The line y = x + 0.5 mm meets the circle of 10 mm at 45 degrees and asin(0.5 / sqrt(2) / 10).
    let wanted = PI / 4. + (0.05 / 2_f64.sqrt()).asin();
    assert!(
        start.abs() < 1e-6 && (end - wanted).abs() < 1e-6,
        "{start} {end}"
    );
}

/// ADR-143: an arc drawn between two lines turns until it meets both smoothly.
#[test]
fn a_drawn_arc_turns_with_its_lines() {
    let bend = |follow: bool, lean: f64| {
        let mut part = Part::new();
        part.draw(json!([
            point("ent:a", 0., 0.),
            point("ent:b", 0., 30.),
            line("ent:up", "ent:a", "ent:b"),
        ]))
        .unwrap();
        let mut arc = json!({"operation": "arc", "id": "ent:arc", "center_x": "20 mm", "center_y": "30 mm", "start_point": "ent:b",
            "end_direction_x": "20 mm", "end_direction_y": "50 mm", "clockwise": true, "close_sector": false, "construction": false});
        if follow {
            arc["follow_ends"] = json!(true);
        }
        part.draw(json!([arc])).unwrap();
        let (x, y) = lean.to_radians().sin_cos();
        part.draw(json!([
            point("ent:far", 20. + 40. * x, 50. + 40. * y),
            line("ent:last", "ent:arc_end", "ent:far"),
        ]))
        .unwrap();
        part.draw(json!([{"operation": "vertical", "id": "con:up", "line": "ent:up"}]))
            .unwrap();
        part.draw(
            json!([{"operation": "radius", "id": "con:r", "target": "ent:arc", "expr": "20 mm"}]),
        )
        .unwrap();
        part.draw(json!([{"operation": "angle", "id": "con:lean", "a": "ent:up", "b": "ent:last", "expr": format!("{lean} deg")}]))
            .unwrap();
        for (id, line) in [("con:t1", "ent:up"), ("con:t2", "ent:last")] {
            part.draw(
                json!([{"operation": "tangent", "id": id, "line": line, "curve": "ent:arc"}]),
            )?;
        }
        Ok::<_, String>(part)
    };
    for lean in [90_f64, 75., 60., 45., 110., 130.] {
        let part = bend(true, lean).unwrap();
        let row = part.row();
        let Some(SketchEntity::Arc(arc)) = row.source.find_entity("ent:arc") else {
            panic!("arc")
        };
        assert!(arc.start_angle.is_none() && arc.end_angle.is_none());
        let (start, end) = opencad_sketch::solve::arc_angles(&row.solved, arc).unwrap();
        // It begins straight up and has turned by the lean at its end.
        assert!(
            (end - PI).abs() < 1e-6 || (end + PI).abs() < 1e-6,
            "{lean}: {end}"
        );
        let turn = (end - start).rem_euclid(2. * PI).to_degrees();
        assert!((turn - lean).abs() < 1e-4, "{lean}: {turn}");
    }
    // With stored angles of a quarter turn only a right angle fits.
    assert!(bend(false, 90.).is_ok());
    assert!(bend(false, 60.).is_err());
}

/// Radius and diameter dimensions size an arc, also from a parameter.
#[test]
fn an_arc_takes_a_radius_or_diameter() {
    for (operation, factor) in [("radius", 1.), ("diameter", 2.)] {
        for follow in [false, true] {
            let mut part = Part::new();
            let entry = ParameterEntry::new("param:size", "size", format!("{} mm", 10. * factor));
            part.doc.parameters.add_parameter(entry).unwrap();
            let mut arc = json!({"operation": "arc", "id": "ent:arc", "center_x": "0 mm", "center_y": "0 mm", "start_x": "10 mm", "start_y": "0 mm",
                "end_direction_x": "0 mm", "end_direction_y": "10 mm", "clockwise": false, "close_sector": true, "construction": false});
            if follow {
                arc["follow_ends"] = json!(true);
            }
            part.draw(json!([arc])).unwrap();
            let size = json!({"operation": operation, "id": "con:size", "target": "ent:arc", "expr": "size"});
            part.draw(json!([size])).unwrap();
            // Stored angles already hold the directions of both sides.
            if follow {
                part.draw(json!([
                    {"operation": "horizontal", "id": "con:h", "line": "ent:arc_start_ray"},
                    {"operation": "vertical", "id": "con:v", "line": "ent:arc_end_ray"},
                ]))
                .unwrap();
            }
            for radius in [10., 25., 4.] {
                part.set("size", &format!("{} mm", radius * factor));
                near(part.area(), PI / 4. * radius * radius);
            }
            let before = part.doc.clone();
            for expr in ["0 mm", "-3 mm", "5", "5 deg"] {
                let wrong = json!({"operation": operation, "id": "con:wrong", "target": "ent:arc", "expr": expr});
                assert!(part.draw(json!([wrong])).is_err(), "{expr}");
            }
            let other = json!({"operation": operation, "id": "con:wrong", "target": "ent:arc", "expr": "3 mm"});
            assert!(part
                .draw(json!([other]))
                .unwrap_err()
                .contains("contradictory"));
            assert_eq!(part.doc.sketches, before.sketches);
        }
    }
}

/// ADR-144: corners that store their angles, as rounded before ADR-142, are released.
#[test]
fn stored_round_corners_can_be_released() {
    let mut part = Part::new();
    for (name, value) in [("lean_angle", "80 deg"), ("width", "60 mm")] {
        let entry = ParameterEntry::new(format!("param:{name}"), name, value);
        part.doc.parameters.add_parameter(entry).unwrap();
    }
    part.draw(json!([
        point("ent:a", 0., 0.), point("ent:b", 60., 0.), point("ent:c", 67., 39.), point("ent:d", 7., 39.),
        line("ent:ab", "ent:a", "ent:b"), line("ent:bc", "ent:b", "ent:c"),
        line("ent:cd", "ent:c", "ent:d"), line("ent:da", "ent:d", "ent:a"),
        {"operation": "horizontal", "id": "con:level", "line": "ent:ab"},
        {"operation": "parallel", "id": "con:cd", "a": "ent:ab", "b": "ent:cd"},
        {"operation": "parallel", "id": "con:da", "a": "ent:bc", "b": "ent:da"},
        {"operation": "distance", "id": "con:w", "a": "ent:a", "b": "ent:b", "expr": "width"},
        {"operation": "distance", "id": "con:s", "a": "ent:b", "b": "ent:c", "expr": "40 mm"},
    ]))
    .unwrap();
    part.draw(json!([{"operation": "angle", "id": "con:lean", "a": "ent:ab", "b": "ent:da", "expr": "lean_angle"}]))
        .unwrap();
    let corners = ["ent:a", "ent:b", "ent:c", "ent:d"];
    for corner in corners {
        part.round(corner, "5 mm").unwrap();
    }
    // Write the angles of now into the arcs, and drop what held them smooth.
    let solved = part.row().solved;
    let sketch = &mut part.doc.sketches[0];
    let mut arcs = Vec::new();
    for entity in &mut sketch.entities {
        if let SketchEntity::Arc(arc) = entity {
            let (start, end) = opencad_sketch::solve::arc_angles(&solved, arc).unwrap();
            arc.start_angle = Some(opencad_sketch::Coord::Literal(start));
            arc.end_angle = Some(opencad_sketch::Coord::Literal(end));
            arcs.push(arc.base.id.as_str().to_string());
        }
    }
    sketch
        .constraints
        .retain(|c| !c.id().as_str().contains("smooth"));
    assert_eq!(part.row().releasable_arcs, arcs);
    let area = |lean: f64| {
        60. * 40. * lean.to_radians().sin() - 2. * (lost_at(lean, 5.) + lost_at(180. - lean, 5.))
    };
    near(part.area(), area(80.));
    let kept = part.doc.clone();
    for arc in &arcs {
        part.draw(json!([{"operation": "release_arc", "id": arc}]))
            .unwrap();
        near(part.area(), area(80.));
        let again = part.draw(json!([{"operation": "release_arc", "id": arc}]));
        assert!(again.unwrap_err().contains("already turns"));
    }
    assert!(part.row().releasable_arcs.is_empty());
    assert_eq!(part.row().solved.solve_state, SolveState::FullyConstrained);
    let released = part.doc.clone();
    for lean in [90., 60., 120., 45.] {
        part.set("lean_angle", &format!("{lean} deg"));
        near(part.area(), area(lean));
    }
    part.doc = released;
    for _ in &arcs {
        part.history.undo(&mut part.doc).unwrap();
    }
    assert_eq!(part.doc.sketches, kept.sketches);
}

/// A drawn path keeps its solved shape and its smooth joins.
#[test]
fn a_released_drawn_arc_keeps_the_shape() {
    let mut part = Part::new();
    part.draw(json!([
        point("ent:a", 0., 0.),
        point("ent:b", 0., 30.),
        line("ent:up", "ent:a", "ent:b"),
    ]))
    .unwrap();
    part.draw(json!([{"operation": "arc", "id": "ent:arc", "center_x": "20 mm", "center_y": "30 mm", "start_point": "ent:b",
        "end_direction_x": "20 mm", "end_direction_y": "50 mm", "clockwise": true, "close_sector": false, "construction": false}]))
        .unwrap();
    part.draw(json!([{"operation": "vertical", "id": "con:up", "line": "ent:up"}]))
        .unwrap();
    // The last line is drawn beside the arc's direction and pulled level by a tangent.
    part.draw(json!([
        point("ent:far", 45., 56.),
        line("ent:last", "ent:arc_end", "ent:far")
    ]))
    .unwrap();
    part.draw(
        json!([{"operation": "tangent", "id": "con:t", "line": "ent:last", "curve": "ent:arc"}]),
    )
    .unwrap();
    let before = part.row().solved;
    let count = part.doc.sketches[0].constraints.len();
    part.draw(json!([{"operation": "release_arc", "id": "ent:arc"}]))
        .unwrap();
    let row = part.row();
    for entity in &before.entities {
        if let SketchEntity::Point(was) = entity {
            let Some(SketchEntity::Point(now)) = row.solved.find_entity(was.base.id.as_str())
            else {
                panic!("point")
            };
            let at = |p: &opencad_sketch::PointEntity| {
                [&p.x, &p.y].map(|c| opencad_sketch::solve::coord_value(c).unwrap())
            };
            let ([ax, ay], [bx, by]) = (at(was), at(now));
            assert!((ax - bx).hypot(ay - by) < 1e-7, "{}", was.base.id);
        }
    }
    // The join with the first line was smooth without a constraint.
    assert_eq!(row.source.constraints.len(), count + 1);
    // Points, lines and unknown names are refused, and so is a second form.
    for wrong in [
        json!([{"operation": "release_arc", "id": "ent:up"}]),
        json!([{"operation": "release_arc", "id": "ent:none"}]),
        json!([{"operation": "release_arc", "id": "ent:arc"}, point("ent:z", 1., 1.)]),
    ] {
        assert!(part.draw(wrong).is_err());
    }
}
