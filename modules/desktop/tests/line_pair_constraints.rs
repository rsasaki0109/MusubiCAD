//! P17-038: parallel, perpendicular and equal lines (integration test: requires OCCT).
use opencad_core::{DocumentId, DocumentMetadata};
use opencad_desktop::{
    editor::{feature_tree, verify_editor_document_native},
    sketch_creation::*,
    sketch_editor::*,
};
use opencad_file::{apply_patch_to_document, DocumentHistory, OcadDocument};
use opencad_graph::ParameterEntry;
use opencad_kernel_occt::OcctGeometryKernel;
use opencad_sketch::{GlobalPlane, SolveState};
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
