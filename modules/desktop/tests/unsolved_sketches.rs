//! ADR-134, ADR-140 and ADR-141: nothing is built on a sketch without a solution or a usable shape (integration test: requires OCCT).
use opencad_core::{DocumentId, DocumentMetadata};
use opencad_desktop::{
    apply_patch_and_regenerate,
    editor::{feature_tree, verify_editor_document_native},
    sketch_creation::*,
    sketch_editor::*,
};
use opencad_feature::FeatureRegistry;
use opencad_file::{apply_patch_to_document, DocumentHistory, OcadDocument};
use opencad_graph::ParameterEntry;
use opencad_kernel_occt::OcctGeometryKernel;
use opencad_sketch::GlobalPlane;
use serde_json::{json, Value};

fn point(id: &str, x: f64, y: f64) -> Value {
    json!({"operation": "point", "id": id, "x": format!("{x} mm"), "y": format!("{y} mm"), "create": true})
}
fn line(id: &str, start: &str, end: &str) -> Value {
    json!({"operation": "line", "id": id, "start": start, "end": end, "construction": false})
}
fn side(id: &str, a: &str, b: &str, expr: &str) -> Value {
    json!({"operation": "distance", "id": id, "a": a, "b": b, "expr": expr})
}

fn edit(
    doc: &mut OcadDocument,
    kernel: &OcctGeometryKernel,
    sketch: &str,
    operations: Value,
) -> Result<(), String> {
    let edit: SketchEdit = serde_json::from_value(json!({
        "document_id": "doc:triangle",
        "revision": feature_tree(doc).unwrap().revision,
        "sketch_id": sketch,
        "operations": operations,
    }))
    .unwrap();
    apply_sketch_edit_with_kernel(doc, &edit, &mut DocumentHistory::default(), kernel)
        .map(|_| ())
        .map_err(|error| error.to_string())
}

/// A triangle with sides 40 mm, 30 mm and `side` (50 mm), and its sketch and owner IDs.
fn triangle(kernel: &OcctGeometryKernel) -> (OcadDocument, String, String) {
    let id = DocumentId::new("doc:triangle").unwrap();
    let mut doc = OcadDocument::new(DocumentMetadata::new(id, "Triangle"));
    let entry = ParameterEntry::new("param:side", "side", "50 mm");
    doc.parameters.add_parameter(entry).unwrap();
    let state = sketch_creation_state_with_kernel(&doc, kernel).unwrap();
    let create = SketchCreate {
        document_id: state.document_id,
        revision: state.revision,
        sketch_id: state.suggested_sketch_id,
        feature_id: state.suggested_feature_id,
        name: "Triangle".into(),
        plane: Some(GlobalPlane::XY),
        datum_plane: None,
    };
    apply_sketch_create_with_kernel(&mut doc, &create, &mut DocumentHistory::default(), kernel)
        .unwrap();
    let operations = json!([
        point("ent:a", 0., 0.), point("ent:b", 40., 0.), point("ent:c", 0., 30.),
        line("ent:ab", "ent:a", "ent:b"), line("ent:bc", "ent:b", "ent:c"), line("ent:ca", "ent:c", "ent:a"),
        {"operation": "horizontal", "id": "con:level", "line": "ent:ab"},
        side("con:ab", "ent:a", "ent:b", "40 mm"),
        side("con:ca", "ent:c", "ent:a", "30 mm"),
        side("con:bc", "ent:b", "ent:c", "side"),
    ]);
    edit(&mut doc, kernel, &create.sketch_id, operations).unwrap();
    (doc, create.sketch_id, create.feature_id)
}

fn extrude(doc: &mut OcadDocument, sketch: &str, owner: &str) {
    let patch = json!({"operations": [{"type": "add_feature", "position": {"at": "end"}, "node": {
        "id": "feature:body", "name": "Body", "definition": {
            "type": "extrude", "sketch_feature": owner, "profile_ref": format!("{sketch}/profile:outer"),
            "extent": {"type": "distance", "length": {"value_si": 0.01}}, "operation": "new_body"}}}]});
    apply_patch_to_document(doc, &serde_json::from_value(patch).unwrap()).unwrap();
}

fn set_side(doc: &mut OcadDocument, expr: &str) -> Result<(), String> {
    let patch =
        json!({"operations": [{"type": "set_parameter", "id": "param:side", "expr": expr}]});
    let patch = serde_json::from_value(patch).unwrap();
    apply_patch_and_regenerate(
        doc,
        &patch,
        &OcctGeometryKernel::new(),
        &FeatureRegistry::with_defaults(),
    )
    .map(|_| ())
    .map_err(|error| error.to_string())
}

fn volume_mm3(doc: &OcadDocument) -> Result<f64, String> {
    let checked = verify_editor_document_native(doc).map_err(|error| error.to_string())?;
    Ok(checked.volume_m3.unwrap() * 1e9)
}

#[test]
fn a_size_without_a_solution_is_refused_and_leaves_the_part() {
    let kernel = OcctGeometryKernel::new();
    let (mut doc, sketch, owner) = triangle(&kernel);
    extrude(&mut doc, &sketch, &owner);
    let volume = volume_mm3(&doc).unwrap();
    assert!((volume - 6000.).abs() < 1e-3, "{volume}");
    let before = doc.clone();
    // Sides of 40 mm and 30 mm never span 100 mm.
    let error = set_side(&mut doc, "100 mm").unwrap_err();
    assert!(
        error.contains(&format!("sketch '{sketch}' cannot be solved")),
        "{error}"
    );
    assert_eq!(doc, before);
    // A size with a solution still applies: Heron's area for 40, 30 and 60 mm.
    set_side(&mut doc, "60 mm").unwrap();
    let area = (65_f64 * 25. * 35. * 5.).sqrt();
    let volume = volume_mm3(&doc).unwrap();
    assert!((volume - 10. * area).abs() < 1e-3, "{volume}");
}

#[test]
fn a_stored_part_without_a_solution_reports_it_and_can_be_repaired() {
    let kernel = OcctGeometryKernel::new();
    let (mut doc, sketch, owner) = triangle(&kernel);
    extrude(&mut doc, &sketch, &owner);
    // As written by an older version or by hand, past every check.
    doc.parameters.set_expr("param:side", "100 mm").unwrap();
    let error = volume_mm3(&doc).unwrap_err();
    assert!(error.contains("cannot be solved"), "{error}");
    let mut by_size = doc.clone();
    set_side(&mut by_size, "50 mm").unwrap();
    assert!((volume_mm3(&by_size).unwrap() - 6000.).abs() < 1e-3);
    // Removing the dimension that cannot hold works as well.
    let remove = json!({"operations": [{"type": "remove_sketch_constraint", "sketch_id": sketch, "constraint_id": "con:bc"}]});
    apply_patch_to_document(&mut doc, &serde_json::from_value(remove).unwrap()).unwrap();
    assert!((volume_mm3(&doc).unwrap() - 6000.).abs() < 1e-3);
}

#[test]
fn literal_sizes_are_checked_and_unused_sketches_are_not() {
    let kernel = OcctGeometryKernel::new();
    let (mut doc, sketch, owner) = triangle(&kernel);
    extrude(&mut doc, &sketch, &owner);
    let source = doc
        .sketches
        .iter()
        .find(|s| s.id.as_str() == sketch)
        .unwrap();
    let mut value = serde_json::to_value(source).unwrap();
    for constraint in value["constraints"].as_array_mut().unwrap() {
        if constraint["expr"] == "side" {
            constraint["expr"] = json!("100 mm");
        }
    }

    // A copy that no feature uses does not stop the part.
    let mut unused = value.clone();
    unused["id"] = json!("sketch:unused");
    unused["profiles"] = json!([]);
    let mut spare = doc.clone();
    spare.sketches.push(serde_json::from_value(unused).unwrap());
    assert!((volume_mm3(&spare).unwrap() - 6000.).abs() < 1e-3);

    // Without any parameter the sizes are still checked.
    let at = doc
        .sketches
        .iter()
        .position(|s| s.id.as_str() == sketch)
        .unwrap();
    doc.sketches[at] = serde_json::from_value(value).unwrap();
    doc.parameters = Default::default();
    let error = volume_mm3(&doc).unwrap_err();
    assert!(error.contains("cannot be solved"), "{error}");

    // A name that nothing defines is an error, also when it is the only one.
    let (mut doc, sketch, owner) = triangle(&kernel);
    extrude(&mut doc, &sketch, &owner);
    doc.parameters = Default::default();
    let error = volume_mm3(&doc).unwrap_err();
    assert!(error.contains("side"), "{error}");
}

/// ADR-140: sides of 40 mm and 30 mm just reach 70 mm and 10 mm, but only flat.
#[test]
fn a_size_that_flattens_the_outline_is_refused() {
    let kernel = OcctGeometryKernel::new();
    let (mut doc, sketch, owner) = triangle(&kernel);
    // While drawing, before any feature uses the outline.
    let mut drawn = doc.clone();
    let resize = json!([
        {"operation": "remove_constraint", "id": "con:bc"},
        side("con:flat", "ent:b", "ent:c", "70 mm"),
    ]);
    let error = edit(&mut drawn, &kernel, &sketch, resize).unwrap_err();
    assert!(error.contains("its outline is flat"), "{error}");
    assert_eq!(drawn, doc);

    extrude(&mut doc, &sketch, &owner);
    let before = doc.clone();
    for flat in ["70 mm", "10 mm"] {
        let error = set_side(&mut doc, flat).unwrap_err();
        assert!(
            error.contains(&format!("sketch '{sketch}' has no usable shape")),
            "{error}"
        );
        assert!(error.contains("its outline is flat"), "{error}");
        assert_eq!(doc, before);
    }
    // Close to flat is a real shape: Heron's area with sides in mm.
    for side in [69.999_f64, 69.99999, 10.001] {
        let mut thin = before.clone();
        set_side(&mut thin, &format!("{side} mm")).unwrap();
        let s = (70. + side) / 2.;
        let area = (s * (s - 40.) * (s - 30.) * (s - side)).sqrt();
        let volume = volume_mm3(&thin).unwrap();
        assert!(
            (volume - 10. * area).abs() < 0.02 * 10. * area,
            "{side}: {volume}"
        );
    }
}

#[test]
fn a_stored_flat_sketch_can_be_repaired_in_the_editor() {
    let kernel = OcctGeometryKernel::new();
    let (mut doc, sketch, _) = triangle(&kernel);
    doc.parameters.set_expr("param:side", "70 mm").unwrap();
    // An edit that leaves it flat is refused; the one that repairs it applies.
    let error = edit(
        &mut doc,
        &kernel,
        &sketch,
        json!([point("ent:spare", 5., 5.)]),
    )
    .unwrap_err();
    assert!(error.contains("no usable shape"), "{error}");
    let repair = json!([{"operation": "remove_constraint", "id": "con:bc"}, side("con:new", "ent:b", "ent:c", "50 mm")]);
    edit(&mut doc, &kernel, &sketch, repair).unwrap();
    let flat = json!([{"operation": "remove_constraint", "id": "con:new"}, side("con:bad", "ent:b", "ent:c", "10 mm")]);
    let error = edit(&mut doc, &kernel, &sketch, flat).unwrap_err();
    assert!(error.contains("no usable shape"), "{error}");
}

#[test]
fn a_foil_is_thin_but_not_flat() {
    let kernel = OcctGeometryKernel::new();
    let (mut doc, sketch, owner) = triangle(&kernel);
    // A right triangle of 40 mm by 2 um: below the width at which a flat outline is suspected.
    let thin = json!([
        {"operation": "remove_constraint", "id": "con:bc"}, {"operation": "remove_constraint", "id": "con:ca"},
        {"operation": "vertical", "id": "con:upright", "line": "ent:ca"},
        side("con:thin", "ent:c", "ent:a", "0.002 mm"),
    ]);
    edit(&mut doc, &kernel, &sketch, thin).unwrap();
    extrude(&mut doc, &sketch, &owner);
    let volume = volume_mm3(&doc).unwrap();
    assert!((volume - 0.4).abs() < 1e-3, "{volume}");
}

/// ADR-141: a block of 40 mm by 30 mm with a slot from the top, `side` deep.
#[test]
fn a_slot_deeper_than_its_block_is_refused() {
    let kernel = OcctGeometryKernel::new();
    let id = DocumentId::new("doc:triangle").unwrap();
    let mut doc = OcadDocument::new(DocumentMetadata::new(id, "Block"));
    let entry = ParameterEntry::new("param:side", "side", "20 mm");
    doc.parameters.add_parameter(entry).unwrap();
    let state = sketch_creation_state_with_kernel(&doc, &kernel).unwrap();
    let create = SketchCreate {
        document_id: state.document_id,
        revision: state.revision,
        sketch_id: state.suggested_sketch_id,
        feature_id: state.suggested_feature_id,
        name: "Block".into(),
        plane: Some(GlobalPlane::XY),
        datum_plane: None,
    };
    let history = &mut DocumentHistory::default();
    apply_sketch_create_with_kernel(&mut doc, &create, history, &kernel).unwrap();
    let corners = [
        [0., 0.],
        [40., 0.],
        [40., 30.],
        [30., 30.],
        [30., 10.],
        [10., 10.],
        [10., 30.],
        [0., 30.],
    ];
    let name = |i: usize| format!("ent:p{}", i % 8);
    let mut operations = Vec::new();
    for (i, [x, y]) in corners.into_iter().enumerate() {
        operations.push(point(&name(i), x, y));
    }
    for i in 0..8 {
        let id = format!("ent:l{i}");
        operations.push(line(&id, &name(i), &name(i + 1)));
        let way = if i % 2 == 0 { "horizontal" } else { "vertical" };
        operations.push(json!({"operation": way, "id": format!("con:way{i}"), "line": id}));
    }
    for (i, size) in [
        (0, "40 mm"),
        (1, "30 mm"),
        (2, "10 mm"),
        (3, "side"),
        (4, "20 mm"),
        (5, "side"),
    ] {
        operations.push(side(&format!("con:size{i}"), &name(i), &name(i + 1), size));
    }
    edit(
        &mut doc,
        &kernel,
        &create.sketch_id,
        Value::Array(operations),
    )
    .unwrap();
    extrude(&mut doc, &create.sketch_id, &create.feature_id);
    assert!((volume_mm3(&doc).unwrap() - 8000.).abs() < 1e-3);
    set_side(&mut doc, "29 mm").unwrap();
    assert!((volume_mm3(&doc).unwrap() - 6200.).abs() < 1e-3);
    let before = doc.clone();
    let error = set_side(&mut doc, "35 mm").unwrap_err();
    assert!(
        error.contains("has an outline that crosses itself: 'ent:l0' and 'ent:l3'"),
        "{error}"
    );
    assert_eq!(doc, before);
}

#[test]
fn a_crossed_outline_without_sizes_or_parameters_is_refused() {
    let kernel = OcctGeometryKernel::new();
    let (mut doc, sketch, owner) = triangle(&kernel);
    extrude(&mut doc, &sketch, &owner);
    let mut drawn = serde_json::to_value(&doc.sketches[0]).unwrap();
    drawn["constraints"] = json!([]);
    // The corners a, b, c and d of a bow tie: 40 mm by 30 mm.
    let entities = drawn["entities"].as_array_mut().unwrap();
    entities.retain(|e| e["id"] != "ent:ca");
    for entity in entities.iter_mut() {
        for (id, x, y) in [
            ("ent:a", 0., 0.),
            ("ent:b", 0.04, 0.03),
            ("ent:c", 0.04, 0.),
        ] {
            if entity["id"] == id {
                (entity["x"], entity["y"]) = (json!(x), json!(y));
            }
        }
    }
    entities.extend([
        json!({"type": "point", "id": "ent:d", "construction": false, "x": 0., "y": 0.03}),
        json!({"type": "line", "id": "ent:cd", "construction": false, "start": "ent:c", "end": "ent:d"}),
        json!({"type": "line", "id": "ent:da", "construction": false, "start": "ent:d", "end": "ent:a"}),
    ]);
    doc.sketches[0] = serde_json::from_value(drawn).unwrap();
    doc.sketches[0].update_profiles().unwrap();
    for parameters in [doc.parameters.clone(), Default::default()] {
        doc.parameters = parameters;
        let error = volume_mm3(&doc).unwrap_err();
        assert!(
            error.contains("'ent:ab' and 'ent:cd' cross each other"),
            "{error}"
        );
    }
}
