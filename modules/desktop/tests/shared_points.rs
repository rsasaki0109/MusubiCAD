//! ADR-127: lines and arcs share existing points, so drawn curves form paths.
use opencad_core::{DocumentId, DocumentMetadata};
use opencad_desktop::sweep_creation::*;
use opencad_desktop::{
    editor::{feature_tree, verify_editor_document_native},
    sketch_creation::*,
    sketch_editor::*,
};
use opencad_file::{DocumentHistory, OcadDocument};
use opencad_kernel_occt::OcctGeometryKernel;
use opencad_sketch::{Coord, GlobalPlane, SketchEntity};
use serde_json::{json, Value};
use std::f64::consts::PI;

struct Part {
    doc: OcadDocument,
    history: DocumentHistory,
    kernel: OcctGeometryKernel,
}

impl Part {
    fn new() -> Self {
        Self {
            doc: OcadDocument::new(DocumentMetadata::new(
                DocumentId::new("doc:drawn_pipe").unwrap(),
                "Drawn pipe",
            )),
            history: DocumentHistory::default(),
            kernel: OcctGeometryKernel::new(),
        }
    }

    /// Sketch and owner IDs of a new sketch.
    fn sketch(&mut self, plane: GlobalPlane) -> (String, String) {
        let state = sketch_creation_state_with_kernel(&self.doc, &self.kernel).unwrap();
        let create = SketchCreate {
            document_id: state.document_id,
            revision: state.revision,
            sketch_id: state.suggested_sketch_id,
            feature_id: state.suggested_feature_id,
            name: "Drawn".into(),
            plane: Some(plane),
            datum_plane: None,
        };
        let ids = (create.sketch_id.clone(), create.feature_id.clone());
        apply_sketch_create_with_kernel(&mut self.doc, &create, &mut self.history, &self.kernel)
            .unwrap();
        ids
    }

    fn draw(&mut self, sketch: &str, operations: Value) -> Result<(), String> {
        let edit: SketchEdit = serde_json::from_value(json!({
            "document_id": "doc:drawn_pipe",
            "revision": feature_tree(&self.doc).unwrap().revision,
            "sketch_id": sketch,
            "operations": operations,
        }))
        .map_err(|error| error.to_string())?;
        apply_sketch_edit_with_kernel(&mut self.doc, &edit, &mut self.history, &self.kernel)
            .map(|_| ())
            .map_err(|error| error.to_string())
    }

    fn entities(&self, sketch: &str) -> &[SketchEntity] {
        let sketch = self.doc.sketches.iter().find(|s| s.id.as_str() == sketch);
        &sketch.unwrap().entities
    }
}

fn point(id: &str, x: f64, y: f64) -> Value {
    json!({"operation": "point", "id": id, "x": format!("{x} mm"), "y": format!("{y} mm"), "create": true})
}
fn line(id: &str, start: &str, end: &str) -> Value {
    json!({"operation": "line", "id": id, "start": start, "end": end, "construction": false})
}
/// An arc about (x, y) mm between two ends given as fields.
fn arc(id: &str, [x, y]: [f64; 2], clockwise: bool, ends: Value) -> Value {
    let mut form = json!({"operation": "arc", "id": id, "center_x": format!("{x} mm"), "center_y": format!("{y} mm"),
        "clockwise": clockwise, "close_sector": false, "construction": false});
    form.as_object_mut()
        .unwrap()
        .extend(ends.as_object().unwrap().clone());
    form
}
fn upward(part: &mut Part) -> (String, String) {
    let ids = part.sketch(GlobalPlane::XZ);
    let up = [
        point("ent:a", 0., 0.),
        point("ent:b", 0., 30.),
        line("ent:up", "ent:a", "ent:b"),
    ];
    part.draw(&ids.0, json!(up)).unwrap();
    ids
}

#[test]
fn curves_drawn_one_by_one_form_a_sweep_path() {
    let mut part = Part::new();
    let (section, section_owner) = part.sketch(GlobalPlane::XY);
    let circle = json!({"operation": "circle", "id": "ent:c", "center": "ent:m", "radius": "5 mm", "construction": false, "create": true});
    part.draw(&section, json!([point("ent:m", 0., 0.), circle]))
        .unwrap();
    let (path, path_owner) = upward(&mut part);

    let bend = arc(
        "ent:bend",
        [20., 30.],
        true,
        json!({"start_point": "ent:b", "end_direction_x": "20 mm", "end_direction_y": "55 mm"}),
    );
    part.draw(&path, json!([bend])).unwrap();
    // Only the centre and the far end are new.
    assert_eq!(part.entities(&path).len(), 6);
    let made = part.entities(&path).iter().find_map(|e| match e {
        SketchEntity::Arc(arc) => Some(arc),
        _ => None,
    });
    let made = made.unwrap();
    assert_eq!(made.start_point.as_ref().unwrap().as_str(), "ent:bend_end");
    assert_eq!(made.end_point.as_ref().unwrap().as_str(), "ent:b");

    let across = [
        point("ent:d", 45., 50.),
        line("ent:across", "ent:bend_end", "ent:d"),
    ];
    part.draw(&path, json!(across)).unwrap();

    let state = sweep_creation_state_with_kernel(&part.doc, &part.kernel).unwrap();
    let choice = state.choices.first().expect("a drawn sweep");
    assert_eq!(choice.sketch_feature, section_owner);
    assert_eq!(choice.path_sketch_feature, path_owner);
    let create = SweepCreate {
        document_id: state.document_id,
        revision: state.revision,
        sketch_feature: section_owner,
        profile_ref: choice.profile_ref.clone(),
        path_sketch_feature: path_owner,
        mode: state.modes[0],
        name: "Pipe".into(),
    };
    let plan = plan_sweep_create_with_kernel(&part.doc, &create, &part.kernel).unwrap();
    let expected = PI * 25. * (55. + 10. * PI) * 1e-9;
    assert!((plan.volume_m3 / expected - 1.).abs() < 1e-6);
}

#[test]
fn an_arc_can_close_a_loop_between_two_existing_points() {
    for (clockwise, start, end) in [(false, "ent:a", "ent:d"), (true, "ent:d", "ent:a")] {
        let mut part = Part::new();
        let (id, owner) = upward(&mut part);
        let across = [
            point("ent:d", 30., 30.),
            line("ent:across", "ent:b", "ent:d"),
        ];
        part.draw(&id, json!(across)).unwrap();
        let before = part.doc.clone();
        let round = arc(
            "ent:round",
            [0., 30.],
            clockwise,
            json!({"start_point": start, "end_point": end}),
        );
        part.draw(&id, json!([round])).unwrap();
        assert_eq!(part.entities(&id).len(), 7);
        // Whichever way round the pieces were drawn, they bound one solid.
        let mut solid = part.doc.clone();
        let extrude = serde_json::from_value(
            json!({"operations": [{"type": "add_feature", "position": {"at": "end"}, "node": {
            "id": "feature:body", "name": "Body", "definition": {
                "type": "extrude", "sketch_feature": owner, "profile_ref": format!("{id}/profile:outer"),
                "extent": {"type": "distance", "length": {"value_si": 0.01}}, "operation": "new_body"}}}]}),
        );
        opencad_file::apply_patch_to_document(&mut solid, &extrude.unwrap()).unwrap();
        let volume = verify_editor_document_native(&solid).unwrap().volume_m3;
        let expected = PI / 4. * 0.03 * 0.03 * 0.01;
        assert!((volume.unwrap() / expected - 1.).abs() < 1e-6);
        part.history.undo(&mut part.doc).unwrap();
        assert_eq!(part.doc.sketches, before.sketches);
    }
}

#[test]
fn shared_points_follow_the_solved_sketch() {
    let mut part = Part::new();
    let (id, _) = upward(&mut part);
    // The point is authored at 30 mm; the dimension moves it to 40 mm.
    let distance = json!({"operation": "distance", "id": "con:d", "a": "ent:a", "b": "ent:b", "expr": "40 mm"});
    let vertical = json!({"operation": "vertical", "id": "con:v", "line": "ent:up"});
    part.draw(&id, json!([vertical, distance])).unwrap();
    let solved = |part: &Part, id: &str, point: &str| {
        let state = sketch_editor_state_with_kernel(&part.doc, &part.kernel).unwrap();
        let row = state.sketches.iter().find(|s| s.source.id.as_str() == id);
        match row.unwrap().solved.find_entity(point) {
            Some(SketchEntity::Point(p)) => match (&p.x, &p.y) {
                (Coord::Literal(x), Coord::Literal(y)) => [*x, *y],
                other => panic!("{other:?}"),
            },
            other => panic!("{other:?}"),
        }
    };
    let top = solved(&part, &id, "ent:b");
    let center = [top[0] * 1000. + 20., top[1] * 1000.];
    let bend = arc(
        "ent:bend",
        center,
        true,
        json!({"start_point": "ent:b", "end_direction_x": format!("{} mm", center[0]), "end_direction_y": format!("{} mm", center[1] + 30.)}),
    );
    part.draw(&id, json!([bend])).unwrap();
    let (after, end) = (
        solved(&part, &id, "ent:b"),
        solved(&part, &id, "ent:bend_end"),
    );
    assert!((after[0] - top[0]).hypot(after[1] - top[1]) < 1e-7);
    assert!((end[0] - top[0] - 0.02).hypot(end[1] - top[1] - 0.02) < 1e-7);
}

#[test]
fn unusable_ends_refuse_without_changes() {
    let mut part = Part::new();
    let (id, _) = upward(&mut part);
    let start = json!({"start_x": "0 mm", "start_y": "0 mm"});
    let merge = |a: &Value, b: Value| {
        let mut all = a.clone();
        all.as_object_mut()
            .unwrap()
            .extend(b.as_object().unwrap().clone());
        all
    };
    let away = json!({"end_direction_x": "20 mm", "end_direction_y": "50 mm"});
    let before = (part.doc.clone(), part.history.undo_len());
    for (center, ends, reason) in [
        (
            [20., 30.],
            merge(&away, json!({"start_point": "ent:gone"})),
            "not an existing ordinary point",
        ),
        (
            [20., 30.],
            merge(&away, json!({"start_point": "ent:up"})),
            "not an existing ordinary point",
        ),
        (
            [20., 30.],
            merge(&away, json!({"start_point": "ent:b", "start_x": "0 mm"})),
            "not both",
        ),
        ([20., 30.], away.clone(), "explicit units"),
        (
            [20., 30.],
            json!({"start_point": "ent:b"}),
            "explicit units",
        ),
        (
            [20., 30.],
            json!({"start_point": "ent:b", "end_point": "ent:b"}),
            "sub-full-turn",
        ),
        // sqrt(20^2 + 30^2) - 20 = 16.055513 mm
        (
            [20., 30.],
            json!({"start_point": "ent:b", "end_point": "ent:a"}),
            "16.055513 mm away",
        ),
        (
            [0., 0.],
            merge(&start, json!({"end_point": "ent:b"})),
            "30.000000 mm away",
        ),
    ] {
        let error = part
            .draw(&id, json!([arc("ent:x", center, true, ends)]))
            .unwrap_err();
        assert!(error.contains(reason), "{reason}: {error}");
    }
    let error = part
        .draw(&id, json!([line("ent:x", "ent:a", "ent:a")]))
        .unwrap_err();
    assert!(error.contains("two different"), "{error}");
    assert_eq!(part.doc, before.0);
    assert_eq!(part.history.undo_len(), before.1);
}

#[test]
fn tangent_constraints_smooth_a_drawn_path() {
    let mut part = Part::new();
    let (section, section_owner) = part.sketch(GlobalPlane::XY);
    let circle = json!({"operation": "circle", "id": "ent:c", "center": "ent:m", "radius": "5 mm", "construction": false, "create": true});
    part.draw(&section, json!([point("ent:m", 0., 0.), circle]))
        .unwrap();
    let (path, path_owner) = upward(&mut part);
    let bend = arc(
        "ent:bend",
        [20., 30.],
        true,
        json!({"start_point": "ent:b", "end_direction_x": "20 mm", "end_direction_y": "55 mm"}),
    );
    // The last line leaves the arc 6 mm off its direction.
    part.draw(&path, json!([bend])).unwrap();
    let across = [
        point("ent:d", 45., 56.),
        line("ent:across", "ent:bend_end", "ent:d"),
    ];
    part.draw(&path, json!(across)).unwrap();
    let pipe = |part: &Part| {
        let state = sweep_creation_state_with_kernel(&part.doc, &part.kernel).unwrap();
        let create = SweepCreate {
            document_id: state.document_id,
            revision: state.revision,
            sketch_feature: section_owner.clone(),
            profile_ref: format!("{section}/profile:outer"),
            path_sketch_feature: path_owner.clone(),
            mode: state.modes[0],
            name: "Pipe".into(),
        };
        plan_sweep_create_with_kernel(&part.doc, &create, &part.kernel).map(|plan| plan.volume_m3)
    };
    let error = pipe(&part).unwrap_err().to_string();
    assert!(error.contains("sharp corner"), "{error}");

    let before = part.doc.clone();
    let tangent = |id: &str, line: &str, curve: &str| json!([{"operation": "tangent", "id": id, "line": line, "curve": curve}]);
    for (line, curve) in [
        ("ent:across", "ent:up"),
        ("ent:bend", "ent:bend"),
        ("ent:a", "ent:bend"),
    ] {
        let error = part
            .draw(&path, tangent("con:bad", line, curve))
            .unwrap_err();
        assert!(error.contains("line/circle/arc"), "{error}");
    }
    assert_eq!(part.doc.sketches, before.sketches);
    part.draw(&path, tangent("con:out", "ent:across", "ent:bend"))
        .unwrap();
    part.draw(&path, tangent("con:in", "ent:up", "ent:bend"))
        .unwrap();

    let state = sketch_editor_state_with_kernel(&part.doc, &part.kernel).unwrap();
    let row = state.sketches.iter().find(|r| r.source.id.as_str() == path);
    let row = row.unwrap();
    assert_eq!(row.constraint_targets.arcs, ["ent:bend"]);
    let at = |id: &str| match row.solved.entities.iter().find(|e| e.id().as_str() == id) {
        Some(SketchEntity::Point(p)) => match (&p.x, &p.y) {
            (Coord::Literal(x), Coord::Literal(y)) => [*x, *y],
            _ => panic!("unsolved point"),
        },
        _ => panic!("missing point"),
    };
    let ([ax, ay], [bx, by], [ex, ey], [dx, dy]) =
        (at("ent:a"), at("ent:b"), at("ent:bend_end"), at("ent:d"));
    assert!((bx - ax).abs() < 1e-8 && (dy - ey).abs() < 1e-8);
    let radius = ex - bx;
    let length = (by - ay) + PI / 2. * radius + (dx - ex);
    let volume = pipe(&part).unwrap();
    let expected = PI * 25e-6 * length;
    assert!((volume / expected - 1.).abs() < 1e-6, "{volume} {expected}");

    // The drawn coordinates stay as they were authored, and Undo restores all.
    assert_eq!(
        part.entities(&path),
        &before
            .sketches
            .iter()
            .find(|s| s.id.as_str() == path)
            .unwrap()
            .entities[..]
    );
    part.history.undo(&mut part.doc).unwrap();
    part.history.undo(&mut part.doc).unwrap();
    assert_eq!(part.doc.sketches, before.sketches);
}
