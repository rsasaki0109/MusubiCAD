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
