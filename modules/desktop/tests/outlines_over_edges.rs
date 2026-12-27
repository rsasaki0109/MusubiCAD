//! MCAD-P17-051: outlines of separate features may cross each other, because each
//! feature is its own boolean operation (integration test: requires OCCT).
use opencad_desktop::editor::verify_editor_document_native;
use opencad_desktop::{inspect_ocad_regeneration, new_regeneration_warnings};
use opencad_feature::FeatureDefinition;
use opencad_file::OcadDocument;
use opencad_geometry::ExtrudeOperation;
use serde_json::{json, Value};
use std::f64::consts::PI;

const PLATE_MM2: f64 = 60. * 40.;

fn rectangle(name: &str, corner: [f64; 2], size: [f64; 2]) -> Vec<Value> {
    let at = |i: usize| {
        let (right, up) = ([0., 1., 1., 0.][i], [0., 0., 1., 1.][i]);
        [corner[0] + right * size[0], corner[1] + up * size[1]].map(|v| v / 1000.)
    };
    (0..4)
        .flat_map(|i| {
            let ([x, y], next) = (at(i), (i + 1) % 4);
            [
                json!({"type": "point", "id": format!("ent:{name}{i}"), "construction": false, "x": x, "y": y}),
                json!({"type": "line", "id": format!("ent:{name}{i}{next}"), "construction": false,
                    "start": format!("ent:{name}{i}"), "end": format!("ent:{name}{next}")}),
            ]
        })
        .collect()
}

fn circle(x: f64, y: f64, radius: f64) -> Vec<Value> {
    vec![
        json!({"type": "point", "id": "ent:m", "construction": false, "x": x / 1000., "y": y / 1000.}),
        json!({"type": "circle", "id": "ent:k", "construction": false, "center": "ent:m", "radius": radius / 1000.}),
    ]
}

/// A 60 mm by 40 mm plate, then `tool` from the same sketch.
fn plate(tool: Vec<Value>, operation: &str) -> OcadDocument {
    let mut doc = OcadDocument::new(opencad_core::DocumentMetadata::new(
        opencad_core::DocumentId::new("doc:plate").unwrap(),
        "Plate",
    ));
    let mut entities = rectangle("p", [0., 0.], [60., 40.]);
    entities.extend(tool);
    let mut sketch: opencad_sketch::Sketch = serde_json::from_value(json!({
        "id": "sketch:s", "name": "S", "workplane": opencad_sketch::Workplane::xy(),
        "entities": entities, "constraints": [],
    }))
    .unwrap();
    sketch.update_profiles().unwrap();
    // Circles come first, then chains of lines.
    let refs: Vec<_> = sketch.profiles.iter().map(|p| p.id.clone()).collect();
    let (plate, tool) = if refs[0].starts_with("profile:circle") {
        (&refs[1], &refs[0])
    } else {
        (&refs[0], &refs[1])
    };
    let extrude = |id: &str, profile: &str, operation: &str, target: Option<&str>| {
        json!({"type": "add_feature", "position": {"at": "end"}, "node": {"id": id, "name": id, "definition": {
            "type": "extrude", "sketch_feature": "feature:s", "profile_ref": profile, "operation": operation,
            "extent": {"type": "distance", "length": {"value_si": 0.01}}, "target_feature": target}}})
    };
    doc.sketches.push(sketch);
    let patch = json!({"operations": [
        {"type": "add_feature", "position": {"at": "end"}, "node": {"id": "feature:s", "name": "S",
            "definition": {"type": "sketch", "sketch_id": "sketch:s"}}},
        extrude("feature:plate", plate, "new_body", None),
        extrude("feature:tool", tool, operation, Some("feature:plate")),
    ]});
    opencad_file::apply_patch_to_document(&mut doc, &serde_json::from_value(patch).unwrap())
        .unwrap();
    doc
}

/// Area (mm²) of [`plate`].
fn area(tool: Vec<Value>, operation: &str) -> Result<f64, String> {
    let doc = plate(tool, operation);
    let solid = verify_editor_document_native(&doc).map_err(|e| e.to_string())?;
    Ok(solid.volume_m3.unwrap() * 1e8)
}

#[test]
fn cuts_and_joins_over_the_edge_have_the_exact_area() {
    let disc = PI * 64.;
    for (tool, operation, change) in [
        (circle(30., 20., 8.), "cut", -disc),
        (circle(60., 20., 8.), "cut", -disc / 2.),
        (circle(60., 40., 8.), "cut", -disc / 4.),
        (circle(60., 20., 8.), "join", disc / 2.),
        (rectangle("t", [50., 10.], [30., 20.]), "cut", -200.),
        (rectangle("t", [50., 10.], [10., 20.]), "cut", -200.),
        (rectangle("t", [50., 10.], [30., 20.]), "join", 400.),
    ] {
        let (found, wanted) = (area(tool, operation).unwrap(), PLATE_MM2 + change);
        assert!((found / wanted - 1.).abs() < 1e-9, "{found} not {wanted}");
    }
}

#[test]
fn a_result_that_is_not_one_piece_is_explained() {
    for (tool, operation, wanted) in [
        (
            rectangle("t", [25., -5.], [10., 50.]),
            "cut",
            "got 2 (the result would be 2 separate pieces",
        ),
        (
            circle(100., 20., 8.),
            "join",
            "got 2 (the result would be 2 separate pieces",
        ),
        (
            circle(30., 20., 80.),
            "cut",
            "got 0 (no material would be left",
        ),
    ] {
        let error = area(tool, operation).unwrap_err();
        assert!(
            error.contains("feature:tool") && error.contains(wanted),
            "{error}"
        );
    }
}

/// MCAD-P17-052: a cut that misses its body is a warning, not an error.
#[test]
fn a_cut_that_misses_the_body_warns() {
    let warnings = |doc: &OcadDocument| inspect_ocad_regeneration(doc).unwrap().warnings;
    for (tool, operation, idle) in [
        (circle(100., 20., 8.), "cut", true),
        // Touching the edge from outside removes nothing either.
        (circle(68., 20., 8.), "cut", true),
        (rectangle("t", [60., 10.], [5., 5.]), "cut", true),
        (circle(67.99, 20., 8.), "cut", false),
        (circle(30., 20., 0.05), "cut", false),
        // A join that adds nothing is no cut.
        (circle(30., 20., 8.), "join", false),
    ] {
        let mut doc = plate(tool, operation);
        let found = warnings(&doc);
        assert_eq!(found.len(), usize::from(idle), "{found:?}");
        if idle {
            assert_eq!(found[0].code, "cut_removes_nothing");
            assert_eq!(found[0].target_id.as_deref(), Some("feature:tool"));
            assert!(found[0]
                .message
                .starts_with("feature 'feature:tool' removes nothing from 'feature:plate'"));
            // Only a change that brings the miss reports it.
            assert_eq!(new_regeneration_warnings(&doc, &doc).unwrap(), []);
            let inside = plate(circle(30., 20., 8.), "cut");
            assert_eq!(new_regeneration_warnings(&inside, &doc).unwrap(), found);
            let node = doc
                .feature_nodes
                .iter_mut()
                .find(|n| n.id == "feature:tool");
            node.unwrap().suppressed = true;
            assert_eq!(warnings(&doc), []);
        }
    }
}

/// The plate with a cut pattern of a disc of 4 mm radius at `x`, 20 mm.
fn punched(x: f64, mut pattern: Value) -> OcadDocument {
    let mut doc = plate(circle(x, 20., 4.), "cut");
    doc.semantic_refs.push(opencad_geometry::TopoRef::face(
        opencad_core::TopoRefId::new("ref:face:right").unwrap(),
        "feature:plate",
        "+x",
    ));
    let tool = doc
        .feature_nodes
        .iter_mut()
        .find(|n| n.id == "feature:tool");
    let FeatureDefinition::Extrude(tool) = &mut tool.unwrap().definition else {
        panic!("extrude");
    };
    (tool.operation, tool.target_feature) = (ExtrudeOperation::NewBody, None);
    pattern["source_feature"] = json!("feature:tool");
    pattern["target_feature"] = json!("feature:plate");
    pattern["operation"] = json!("cut");
    let patch = json!({"operations": [{"type": "add_feature", "position": {"at": "end"},
        "node": {"id": "feature:row", "name": "Row", "definition": pattern}}]});
    opencad_file::apply_patch_to_document(&mut doc, &serde_json::from_value(patch).unwrap())
        .unwrap();
    doc
}

/// MCAD-P17-054: some copies of a cut pattern miss the plate.
#[test]
fn copies_that_miss_the_body_are_named() {
    let row = |pitch: f64, count: u32| {
        json!({"type": "linear_pattern", "direction_m": [1., 0., 0.],
            "spacing": {"value_si": pitch / 1000.}, "count": count})
    };
    let ring = json!({"type": "circular_pattern", "axis_origin_m": [0.03, 0.02, 0.],
        "axis_direction_m": [0., 0., 1.], "count": 4});
    let mirror = json!({"type": "mirror_pattern", "plane_origin_m": [0.06, 0., 0.],
        "plane_normal_m": [2., 0., 0.]});
    for (x, pattern, wanted) in [
        (10., row(20., 3), None),
        // The third hole crosses the edge, which is no miss.
        (10., row(25., 3), None),
        (
            10.,
            row(20., 4),
            Some("copy 4 of pattern 'feature:row' removes nothing"),
        ),
        (
            10.,
            row(20., 5),
            Some("copies 4, 5 of pattern 'feature:row' remove nothing"),
        ),
        // Copies that lie on each other all reach the plate.
        (30., ring.clone(), None),
        (55., ring, Some("copies 2, 4 of pattern")),
        (57., mirror.clone(), None),
        (50., mirror.clone(), Some("copy 2 of pattern")),
        (70., mirror, Some("copy 1 of pattern")),
    ] {
        let doc = punched(x, pattern);
        let found = inspect_ocad_regeneration(&doc).unwrap().warnings;
        assert_eq!(found.len(), usize::from(wanted.is_some()), "{found:?}");
        if let Some(wanted) = wanted {
            assert_eq!(found[0].code, "copy_removes_nothing");
            assert_eq!(found[0].target_id.as_deref(), Some("feature:row"));
            assert!(found[0].message.starts_with(wanted), "{found:?}");
        }
    }
    // MCAD-P17-056: a face of a part gives the same plane. The plate is at x = 0 to
    // 60 mm, so its right side is the plane above.
    let at_face = json!({"type": "mirror_pattern", "plane_origin_m": [0., 0., 0.],
        "plane_normal_m": [0., 0., 1.], "plane_face_ref": "ref:face:right"});
    for (x, wanted) in [
        (57., None),
        (50., Some("copy 2 of pattern")),
        (70., Some("copy 1 of pattern")),
    ] {
        let doc = punched(x, at_face.clone());
        let found = inspect_ocad_regeneration(&doc).unwrap().warnings;
        assert_eq!(found.len(), usize::from(wanted.is_some()), "{found:?}");
        if let Some(wanted) = wanted {
            assert_eq!(found[0].code, "copy_removes_nothing");
            assert!(found[0].message.starts_with(wanted), "{found:?}");
        }
    }
    // One warning, not two, if the whole pattern misses.
    let found = inspect_ocad_regeneration(&punched(100., row(20., 2)))
        .unwrap()
        .warnings;
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].code, "cut_removes_nothing");
}
