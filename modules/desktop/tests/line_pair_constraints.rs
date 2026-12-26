//! P17-038 to P17-042: symmetric, angled, parallel, perpendicular and equal lines (integration test: requires OCCT).
use opencad_core::{DocumentId, DocumentMetadata};
use opencad_desktop::{
    editor::{feature_tree, verify_editor_document_native},
    sketch_creation::*,
    sketch_editor::*,
};
use opencad_file::{apply_patch_to_document, DocumentHistory, OcadDocument};
use opencad_graph::ParameterEntry;
use opencad_kernel_occt::OcctGeometryKernel;
use opencad_sketch::{Coord, GlobalPlane, SketchEntity, SolveState};
use serde_json::{json, Value};

struct Part {
    doc: OcadDocument,
    history: DocumentHistory,
    kernel: OcctGeometryKernel,
    sketch: String,
    owner: String,
}

impl Part {
    /// A crooked quadrilateral with a length parameter `side` of 40 mm.
    fn quadrilateral() -> Self {
        let kernel = OcctGeometryKernel::new();
        let id = DocumentId::new("doc:pairs").unwrap();
        let mut doc = OcadDocument::new(DocumentMetadata::new(id, "Pairs"));
        let entry = ParameterEntry::new("param:side", "side", "40 mm");
        doc.parameters.add_parameter(entry).unwrap();
        let state = sketch_creation_state_with_kernel(&doc, &kernel).unwrap();
        let create = SketchCreate {
            document_id: state.document_id,
            revision: state.revision,
            sketch_id: state.suggested_sketch_id,
            feature_id: state.suggested_feature_id,
            name: "Outline".into(),
            plane: Some(GlobalPlane::XY),
            datum_plane: None,
        };
        let mut history = DocumentHistory::default();
        apply_sketch_create_with_kernel(&mut doc, &create, &mut history, &kernel).unwrap();
        let mut part = Self {
            doc,
            history,
            kernel,
            sketch: create.sketch_id,
            owner: create.feature_id,
        };
        let point = |id: &str, x: f64, y: f64| json!({"operation": "point", "id": id, "x": format!("{x} mm"), "y": format!("{y} mm"), "create": true});
        let line = |id: &str, a: &str, b: &str| json!({"operation": "line", "id": id, "start": a, "end": b, "construction": false});
        part.draw(json!([
            point("ent:a", 0., 0.),
            point("ent:b", 38., 3.),
            point("ent:c", 41., 33.),
            point("ent:d", 4., 29.),
            line("ent:ab", "ent:a", "ent:b"),
            line("ent:bc", "ent:b", "ent:c"),
            line("ent:cd", "ent:c", "ent:d"),
            line("ent:da", "ent:d", "ent:a"),
        ]))
        .unwrap();
        part
    }

    fn draw(&mut self, operations: Value) -> Result<(), String> {
        let edit: SketchEdit = serde_json::from_value(json!({
            "document_id": "doc:pairs",
            "revision": feature_tree(&self.doc).unwrap().revision,
            "sketch_id": self.sketch,
            "operations": operations,
        }))
        .unwrap();
        apply_sketch_edit_with_kernel(&mut self.doc, &edit, &mut self.history, &self.kernel)
            .map(|_| ())
            .map_err(|error| error.to_string())
    }

    fn state(&self) -> SolveState {
        let state = sketch_editor_state_with_kernel(&self.doc, &self.kernel).unwrap();
        state.sketches[0].solved.solve_state.clone()
    }

    /// Area of the outline in mm², measured on a 10 mm solid.
    fn area(&self) -> f64 {
        let mut solid = self.doc.clone();
        let patch = json!({"operations": [{"type": "add_feature", "position": {"at": "end"}, "node": {
            "id": "feature:body", "name": "Body", "definition": {
                "type": "extrude", "sketch_feature": self.owner, "profile_ref": format!("{}/profile:outer", self.sketch),
                "extent": {"type": "distance", "length": {"value_si": 0.01}}, "operation": "new_body"}}}]});
        apply_patch_to_document(&mut solid, &serde_json::from_value(patch).unwrap()).unwrap();
        let checked = verify_editor_document_native(&solid).unwrap();
        checked.volume_m3.unwrap() * 1e8
    }
}

fn pair(operation: &str, id: &str, a: &str, b: &str) -> Value {
    json!({"operation": operation, "id": id, "a": a, "b": b})
}

#[test]
fn four_relations_and_one_size_make_a_square() {
    let mut part = Part::quadrilateral();
    let drawn = part.doc.clone();
    let steps = [
        json!([{"operation": "horizontal", "id": "con:level", "line": "ent:ab"}]),
        json!([pair("parallel", "con:sides", "ent:bc", "ent:da")]),
        json!([pair("perpendicular", "con:corner", "ent:ab", "ent:bc")]),
        json!([pair("equal_length", "con:tall", "ent:ab", "ent:bc")]),
        json!([pair("equal_length", "con:top", "ent:bc", "ent:da")]),
        json!([{"operation": "distance", "id": "con:side", "a": "ent:a", "b": "ent:b", "expr": "side"}]),
    ];
    let count = steps.len();
    for step in steps {
        part.draw(step).unwrap();
    }
    assert_eq!(part.state(), SolveState::FullyConstrained);
    assert!((part.area() - 1600.).abs() < 1e-3, "{}", part.area());
    let finished = part.doc.clone();
    for side in [90., 12.] {
        let expr = format!("{side} mm");
        part.doc.parameters.set_expr("param:side", &expr).unwrap();
        assert!((part.area() - side * side).abs() < 1e-3, "{}", part.area());
    }
    part.doc = finished;
    for _ in 0..count {
        part.history.undo(&mut part.doc).unwrap();
    }
    assert_eq!(part.doc.sketches, drawn.sketches);
}

#[test]
fn wrong_pairs_refuse_without_changes() {
    let mut part = Part::quadrilateral();
    let before = part.doc.clone();
    for operation in ["parallel", "perpendicular", "equal_length"] {
        for (a, b, reason) in [
            ("ent:ab", "ent:ab", "two different lines"),
            ("ent:ab", "ent:a", "line"),
            ("ent:ab", "ent:none", "ent:none"),
        ] {
            let error = part
                .draw(json!([pair(operation, "con:bad", a, b)]))
                .unwrap_err();
            assert!(error.contains(reason), "{operation} {a} {b}: {error}");
        }
    }
    // Two lines cannot be parallel and at a right angle.
    let error = part
        .draw(json!([
            pair("parallel", "con:p", "ent:ab", "ent:bc"),
            pair("perpendicular", "con:q", "ent:ab", "ent:bc")
        ]))
        .unwrap_err();
    assert!(error.contains("successfully solved sketch"), "{error}");
    assert_eq!(part.doc, before);
}

/// Angle (deg) in the corner `v` between the points `p` and `q`.
fn corner(part: &Part, [p, v, q]: [&str; 3]) -> f64 {
    let state = sketch_editor_state_with_kernel(&part.doc, &part.kernel).unwrap();
    let at = |id: &str| match state.sketches[0].solved.find_entity(id) {
        Some(SketchEntity::Point(p)) => match (&p.x, &p.y) {
            (Coord::Literal(x), Coord::Literal(y)) => [*x, *y],
            other => panic!("{other:?}"),
        },
        other => panic!("{other:?}"),
    };
    let (p, v, q) = (at(p), at(v), at(q));
    let (a, b) = ([p[0] - v[0], p[1] - v[1]], [q[0] - v[0], q[1] - v[1]]);
    let cross = a[0] * b[1] - a[1] * b[0];
    cross.abs().atan2(a[0] * b[0] + a[1] * b[1]).to_degrees()
}

#[test]
fn an_angle_is_the_one_seen_in_the_corner() {
    let ends = [["ent:d", "ent:a", "ent:b"], ["ent:a", "ent:b", "ent:c"]];
    // Corner a is where one line ends and the other starts; both orders agree.
    for (corner_at, lines) in [
        (ends[0], ["ent:da", "ent:ab"]),
        (ends[1], ["ent:ab", "ent:bc"]),
    ] {
        for [a, b] in [lines, [lines[1], lines[0]]] {
            for wanted in [40., 75., 120., 150.] {
                let mut part = Part::quadrilateral();
                let form = json!({"operation": "angle", "id": "con:angle", "a": a, "b": b, "expr": format!("{wanted} deg")});
                part.draw(json!([form])).unwrap();
                let found = corner(&part, corner_at);
                assert!((found - wanted).abs() < 1e-4, "{a} {b} {wanted}: {found}");
            }
        }
    }
}

#[test]
fn an_angle_follows_its_parameter() {
    let mut part = Part::quadrilateral();
    let entry = ParameterEntry::new("param:lean_angle", "lean_angle", "60 deg");
    part.doc.parameters.add_parameter(entry).unwrap();
    part.draw(json!([
        {"operation": "horizontal", "id": "con:level", "line": "ent:ab"},
        pair("parallel", "con:sides", "ent:bc", "ent:da"),
        pair("parallel", "con:floors", "ent:ab", "ent:cd"),
        {"operation": "distance", "id": "con:wide", "a": "ent:a", "b": "ent:b", "expr": "side"},
        {"operation": "distance", "id": "con:tall", "a": "ent:a", "b": "ent:d", "expr": "30 mm"},
    ]))
    .unwrap();
    part.draw(json!([{"operation": "angle", "id": "con:lean", "a": "ent:ab", "b": "ent:da", "expr": "lean_angle"}]))
        .unwrap();
    assert_eq!(part.state(), SolveState::FullyConstrained);
    // The outline is drawn with about 82 degrees.
    for lean in [60_f64, 90., 35., 110., 5., 175.] {
        let expr = format!("{lean} deg");
        part.doc
            .parameters
            .set_expr("param:lean_angle", &expr)
            .unwrap();
        assert!((corner(&part, ["ent:d", "ent:a", "ent:b"]) - lean).abs() < 1e-4);
        let area = 1200. * lean.to_radians().sin();
        assert!((part.area() - area).abs() < 1e-3, "{lean}: {}", part.area());
    }
}

#[test]
fn angles_from_the_form_keep_their_direction_in_the_file() {
    let mut part = Part::quadrilateral();
    part.draw(json!([{"operation": "angle", "id": "con:corner", "a": "ent:ab", "b": "ent:bc", "expr": "100 deg"}]))
        .unwrap();
    let stored = &part.doc.sketches[0].constraints[0];
    assert_eq!(
        serde_json::to_value(stored).unwrap(),
        json!({"type": "directed_angle", "id": "con:corner", "line_a": "ent:ab", "line_b": "ent:bc", "expr": "180 deg - 100 deg"})
    );
    let folder = tempfile::tempdir().unwrap();
    for name in ["angle.ocad", "angle.ocad.d"] {
        let path = folder.path().join(name);
        let path = path.to_str().unwrap();
        opencad_file::write_ocad(path, &part.doc).unwrap();
        let read = opencad_file::read_ocad(path).unwrap();
        assert_eq!(read.sketches, part.doc.sketches);
    }
}

#[test]
fn unusable_angles_refuse_without_changes() {
    let mut part = Part::quadrilateral();
    let before = part.doc.clone();
    for (a, b, expr, reason) in [
        ("ent:ab", "ent:bc", "0 deg", "between 0 deg and 180 deg"),
        ("ent:ab", "ent:bc", "200 deg", "between 0 deg and 180 deg"),
        ("ent:ab", "ent:bc", "30", "explicit units"),
        ("ent:ab", "ent:bc", "side", "unit kind mismatch"),
        ("ent:ab", "ent:bc", "30 deg + 5 deg", "without + or -"),
        ("ent:ab", "ent:ab", "30 deg", "two different lines"),
        ("ent:ab", "ent:a", "30 deg", "two drawn lines"),
    ] {
        let form = json!({"operation": "angle", "id": "con:bad", "a": a, "b": b, "expr": expr});
        let error = part.draw(json!([form])).unwrap_err();
        assert!(error.contains(reason), "{expr}: {error}");
    }
    assert_eq!(part.doc, before);
}

#[test]
fn circles_of_equal_radius_change_together() {
    let mut part = Part::quadrilateral();
    let point = |id: &str, x: f64| json!({"operation": "point", "id": id, "x": format!("{x} mm"), "y": "15 mm", "create": true});
    let circle = |id: &str, center: &str, radius: f64| json!({"operation": "circle", "id": id, "center": center, "radius": format!("{radius} mm"), "construction": false, "create": true});
    part.draw(json!([
        point("ent:m", 12.),
        point("ent:n", 28.),
        circle("ent:left", "ent:m", 3.),
        circle("ent:right", "ent:n", 5.),
    ]))
    .unwrap();
    let error = part
        .draw(json!([pair(
            "equal_radius",
            "con:bad",
            "ent:left",
            "ent:ab"
        )]))
        .unwrap_err();
    assert!(error.contains("line/circle/arc targets"), "{error}");
    part.draw(json!([
        pair("equal_radius", "con:same", "ent:left", "ent:right"),
        {"operation": "radius", "id": "con:size", "target": "ent:left", "expr": "4 mm"},
    ]))
    .unwrap();
    let state = sketch_editor_state_with_kernel(&part.doc, &part.kernel).unwrap();
    for id in ["ent:left", "ent:right"] {
        match state.sketches[0].solved.find_entity(id) {
            Some(SketchEntity::Circle(c)) => {
                assert!(matches!(c.radius, Coord::Literal(r) if (r - 0.004).abs() < 1e-9));
            }
            other => panic!("{other:?}"),
        }
    }
}

#[test]
fn a_line_is_never_turned_around() {
    let mut part = Part::quadrilateral();
    let point = |id: &str, x: f64, y: f64| json!({"operation": "point", "id": id, "x": format!("{x} mm"), "y": format!("{y} mm"), "create": true});
    let line = |id: &str, a: &str, b: &str| json!({"operation": "line", "id": id, "start": a, "end": b, "construction": true});
    part.draw(json!([
        point("ent:v", 60., 0.),
        point("ent:p", 90., 0.),
        point("ent:q", 90., 5.),
        line("ent:vp", "ent:v", "ent:p"),
        line("ent:vq", "ent:v", "ent:q"),
    ]))
    .unwrap();
    let angle = |expr: &str| json!([{"operation": "angle", "id": "con:wide", "a": "ent:vp", "b": "ent:vq", "expr": expr}]);
    // The drawn corner has 9.5 degrees, so 170 degrees is more than a quarter turn away.
    for wanted in [170., 80., 3.] {
        part.draw(angle(&format!("{wanted} deg"))).unwrap();
        let found = corner(&part, ["ent:p", "ent:v", "ent:q"]);
        assert!((found - wanted).abs() < 1e-4, "{wanted}: {found}");
        part.history.undo(&mut part.doc).unwrap();
    }
}

#[test]
fn a_mirrored_outline_stays_centred() {
    // A construction axis and the quadrilateral become an isosceles trapezoid.
    let mut part = Part::quadrilateral();
    let point = |id: &str, x: f64, y: f64| json!({"operation": "point", "id": id, "x": format!("{x} mm"), "y": format!("{y} mm"), "create": true});
    part.draw(json!([
        point("ent:s", 21., -5.), point("ent:t", 22., 45.),
        {"operation": "line", "id": "ent:axis", "start": "ent:s", "end": "ent:t", "construction": true},
    ]))
    .unwrap();
    let mirror = |id: &str, a: &str, b: &str| json!({"operation": "symmetric", "id": id, "a": a, "b": b, "line": "ent:axis"});
    let size = |id: &str, a: &str, b: &str, expr: &str| json!({"operation": "distance", "id": id, "a": a, "b": b, "expr": expr});
    part.draw(json!([
        {"operation": "vertical", "id": "con:upright", "line": "ent:axis"},
        mirror("con:low", "ent:a", "ent:b"), mirror("con:high", "ent:d", "ent:c"),
        size("con:wide", "ent:a", "ent:b", "side"), size("con:narrow", "ent:c", "ent:d", "20 mm"),
        size("con:slope", "ent:b", "ent:c", "26 mm"),
    ]))
    .unwrap();
    for side in [40_f64, 60., 24.] {
        let drawn = part.doc.clone();
        part.doc
            .parameters
            .set_expr("param:side", format!("{side} mm"))
            .unwrap();
        let height = (26_f64.powi(2) - ((side - 20.) / 2.).powi(2)).sqrt();
        let area = (side + 20.) / 2. * height;
        assert!((part.area() - area).abs() < 1e-3, "{side}: {}", part.area());
        part.doc = drawn;
    }
}

#[test]
fn a_hole_stays_in_the_middle_of_a_diagonal() {
    let mut part = Part::quadrilateral();
    part.draw(json!([
        {"operation": "line", "id": "ent:diagonal", "start": "ent:a", "end": "ent:c", "construction": true},
        {"operation": "point", "id": "ent:m", "x": "15 mm", "y": "10 mm", "create": true},
        {"operation": "midpoint", "id": "con:middle", "point": "ent:m", "line": "ent:diagonal"},
    ]))
    .unwrap();
    let state = sketch_editor_state_with_kernel(&part.doc, &part.kernel).unwrap();
    let at = |id: &str| match state.sketches[0].solved.find_entity(id) {
        Some(SketchEntity::Point(p)) => match (&p.x, &p.y) {
            (Coord::Literal(x), Coord::Literal(y)) => [*x, *y],
            other => panic!("{other:?}"),
        },
        other => panic!("{other:?}"),
    };
    let (a, c, m) = (at("ent:a"), at("ent:c"), at("ent:m"));
    for axis in 0..2 {
        assert!((m[axis] - (a[axis] + c[axis]) / 2.).abs() < 1e-8);
    }

    let before = part.doc.clone();
    let middle = |point: &str, line: &str| json!([{"operation": "midpoint", "id": "con:bad", "point": point, "line": line}]);
    let mirror = |a: &str, b: &str, line: &str| json!([{"operation": "symmetric", "id": "con:bad", "a": a, "b": b, "line": line}]);
    for (form, reason) in [
        (middle("ent:a", "ent:ab"), "is an end of"),
        (middle("ent:ab", "ent:bc"), "targets"),
        (middle("ent:m", "ent:b"), "targets"),
        (
            mirror("ent:b", "ent:b", "ent:diagonal"),
            "two different points",
        ),
        (mirror("ent:b", "ent:a", "ent:diagonal"), "is an end of"),
    ] {
        let error = part.draw(form).unwrap_err();
        assert!(error.contains(reason), "{error}");
    }
    assert_eq!(part.doc, before);
}

#[test]
fn a_corner_slides_along_a_line_and_a_hole_has_a_diameter() {
    let mut part = Part::quadrilateral();
    // A slanted guide from (0, 30) to (60, 60) mm; the corner ends on its extension or on it.
    let point = |id: &str, x: f64, y: f64| json!({"operation": "point", "id": id, "x": format!("{x} mm"), "y": format!("{y} mm"), "create": true});
    part.draw(json!([
        point("ent:g", 0., 30.), point("ent:h", 60., 60.),
        {"operation": "line", "id": "ent:guide", "start": "ent:g", "end": "ent:h", "construction": true},
        {"operation": "point_on_line", "id": "con:on", "point": "ent:c", "line": "ent:guide"},
        point("ent:m", 15., 10.),
        {"operation": "circle", "id": "ent:hole", "center": "ent:m", "radius": "3 mm", "construction": false, "create": true},
        {"operation": "diameter", "id": "con:bore", "target": "ent:hole", "expr": "9 mm"},
    ]))
    .unwrap();
    let state = sketch_editor_state_with_kernel(&part.doc, &part.kernel).unwrap();
    let solved = &state.sketches[0].solved;
    let at = |id: &str| match solved.find_entity(id) {
        Some(SketchEntity::Point(p)) => match (&p.x, &p.y) {
            (Coord::Literal(x), Coord::Literal(y)) => [*x, *y],
            other => panic!("{other:?}"),
        },
        other => panic!("{other:?}"),
    };
    let (g, h, c) = (at("ent:g"), at("ent:h"), at("ent:c"));
    let along = [h[0] - g[0], h[1] - g[1]];
    let off = (along[0] * (c[1] - g[1]) - along[1] * (c[0] - g[0])) / along[0].hypot(along[1]);
    assert!(off.abs() < 1e-8, "{off}");
    let Some(SketchEntity::Circle(hole)) = solved.find_entity("ent:hole") else {
        panic!("hole")
    };
    assert!(matches!(hole.radius, Coord::Literal(r) if (r - 0.0045).abs() < 1e-9));

    let stored = part.doc.sketches[0].constraints.iter();
    let stored = stored
        .filter(|c| c.id().as_str() == "con:on")
        .collect::<Vec<_>>();
    assert_eq!(
        serde_json::to_value(stored).unwrap(),
        json!([{"type": "point_on_line", "id": "con:on", "point": "ent:c", "line": "ent:guide"}])
    );
    let folder = tempfile::tempdir().unwrap();
    for name in ["slide.ocad", "slide.ocad.d"] {
        let path = folder.path().join(name);
        opencad_file::write_ocad(&path, &part.doc).unwrap();
        assert_eq!(
            opencad_file::read_ocad(&path).unwrap().sketches,
            part.doc.sketches
        );
    }

    let before = part.doc.clone();
    for (form, reason) in [
        (
            json!([{"operation": "point_on_line", "id": "con:bad", "point": "ent:g", "line": "ent:guide"}]),
            "is an end of",
        ),
        (
            json!([{"operation": "diameter", "id": "con:bad", "target": "ent:ab", "expr": "9 mm"}]),
            "targets",
        ),
        (
            json!([{"operation": "diameter", "id": "con:bad", "target": "ent:hole", "expr": "0 mm"}]),
            "must be positive",
        ),
    ] {
        let error = part.draw(form).unwrap_err();
        assert!(error.contains(reason), "{error}");
    }
    assert_eq!(part.doc, before);
}
