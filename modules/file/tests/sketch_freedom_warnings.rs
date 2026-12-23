//! Dry-run warns about under-constrained sketches a patch touches
//! (MCAD-P7-009).

use std::path::PathBuf;

use opencad_ai::DesignPatch;
use opencad_core::ValidationLevel;
use opencad_file::{document_warnings, dry_run_patch_document, read_ocad, OcadDocument};

fn repo() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn bracket() -> OcadDocument {
    read_ocad(repo().join("examples/bracket.ocad.d")).expect("bracket")
}

/// `(code, target)` of every warning in a dry-run of `patch` on `doc`.
fn warnings(doc: &OcadDocument, patch: &DesignPatch) -> Vec<(String, Option<String>)> {
    let report = dry_run_patch_document(doc, patch);
    assert!(report.validation.is_ok(), "{:?}", report.validation);
    report
        .validation
        .messages
        .iter()
        .filter(|message| message.level == ValidationLevel::Warning)
        .map(|message| (message.code.clone(), message.target_id.clone()))
        .collect()
}

fn plate_patch() -> serde_json::Value {
    serde_json::from_str(
        &std::fs::read_to_string(repo().join("examples/agent/author_plate_from_empty_patch.json"))
            .expect("read"),
    )
    .expect("json")
}

#[test]
fn a_parameter_edit_warns_about_the_sketch_it_can_skew() {
    // The example bracket is fully constrained, so a width edit is quiet.
    assert!(warnings(
        &bracket(),
        &DesignPatch::set_parameter("param:width", "90 mm")
    )
    .is_empty());

    // Without its horizontal/vertical constraints the base sketch is held
    // by its side lengths only, and the same edit warns.
    let mut doc = bracket();
    let operations: Vec<serde_json::Value> = [
        "con:e0_horizontal",
        "con:e2_horizontal",
        "con:e1_vertical",
        "con:e3_vertical",
    ]
    .iter()
    .map(|id| {
        serde_json::json!({
            "type": "remove_sketch_constraint", "sketch_id": "sketch:base", "constraint_id": id
        })
    })
    .collect();
    let loosen: DesignPatch =
        serde_json::from_value(serde_json::json!({ "operations": operations })).expect("patch");
    opencad_file::apply_patch_to_document(&mut doc, &loosen).expect("loosen");
    assert_eq!(
        warnings(&doc, &DesignPatch::set_parameter("param:width", "90 mm")),
        vec![(
            "sketch_under_constrained".to_string(),
            Some("sketch:base".to_string())
        )]
    );
    // A parameter no sketch uses touches no sketch.
    assert!(warnings(
        &doc,
        &DesignPatch::set_parameter("param:fillet_radius", "2 mm")
    )
    .is_empty());
}

#[test]
fn fully_constrained_authoring_passes_and_dropping_shape_constraints_warns() {
    let empty = OcadDocument::new(bracket().metadata);
    let full: DesignPatch = serde_json::from_value(plate_patch()).expect("patch");
    assert!(warnings(&empty, &full).is_empty());

    let mut loose = plate_patch();
    loose["operations"]
        .as_array_mut()
        .expect("operations")
        .retain(|operation| {
            !matches!(
                operation["constraint"]["type"].as_str(),
                Some("horizontal" | "vertical")
            )
        });
    let loose: DesignPatch = serde_json::from_value(loose).expect("patch");
    assert_eq!(
        warnings(&empty, &loose),
        vec![(
            "sketch_under_constrained".to_string(),
            Some("sketch:base".to_string())
        )]
    );
}

/// Bracket whose base outline has lost one shape constraint.
fn loose_bracket() -> OcadDocument {
    let mut doc = bracket();
    let loosen: DesignPatch = serde_json::from_value(serde_json::json!({ "operations": [{
        "type": "remove_sketch_constraint",
        "sketch_id": "sketch:base",
        "constraint_id": "con:e1_vertical"
    }] }))
    .expect("patch");
    opencad_file::apply_patch_to_document(&mut doc, &loosen).expect("loosen");
    doc
}

#[test]
fn a_document_warns_about_sketches_its_parameters_can_skew() {
    assert!(document_warnings(&bracket()).is_empty());

    let found = document_warnings(&loose_bracket());
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].code, "sketch_under_constrained");
    assert_eq!(found[0].level, ValidationLevel::Warning);
    assert_eq!(found[0].target_id.as_deref(), Some("sketch:base"));
    assert!(
        found[0].message.contains("1 remaining degree of freedom"),
        "{}",
        found[0].message
    );
}

#[test]
fn a_sketch_without_parameter_driven_dimensions_is_not_reported() {
    // Same loose outline, but with fixed dimensions: no parameter moves it.
    let mut doc = loose_bracket();
    for sketch in &mut doc.sketches {
        for constraint in &mut sketch.constraints {
            if let opencad_sketch::Constraint::Distance { expr, .. } = constraint {
                *expr = opencad_core::Expression::new("40 mm").expect("literal");
            }
        }
    }
    assert!(document_warnings(&doc).is_empty());
}

#[test]
fn a_bare_rectangle_does_not_warn_about_zero_degrees_of_freedom() {
    let doc = read_ocad(repo().join("examples/datum_plate.ocad.d")).expect("plate");
    let rectangle = &doc.sketches[0].entities[0];
    assert!(matches!(
        rectangle,
        opencad_sketch::SketchEntity::Rectangle(_)
    ));
    let patch: DesignPatch = serde_json::from_value(serde_json::json!({ "operations": [
        {
            "type": "add_sketch",
            "id": "sketch:second_plate",
            "name": "Second plate",
            "workplane": doc.sketches[0].workplane
        },
        {
            "type": "add_sketch_entity",
            "sketch_id": "sketch:second_plate",
            "entity": rectangle
        }
    ] }))
    .expect("patch");
    assert!(warnings(&doc, &patch).is_empty());
}
