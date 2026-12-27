//! ADR-154: review of a proposed DesignPatch (integration test: requires OCCT).
use opencad_core::{Assertion, AssertionKind, AssertionSeverity};
use opencad_desktop::editor::feature_tree;
use opencad_desktop::proposal::*;
use opencad_desktop::undo_document_with_history;
use opencad_file::{read_ocad, write_expanded_dir, OcadDocument};
use serde_json::{json, Value};

const EXAMPLES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples");

/// Fresh copy of the 40 x 30 x 10 mm stock (0.0324 kg), at most 0.035 kg.
fn stock() -> (tempfile::TempDir, String) {
    let mut doc = read_ocad(format!("{EXAMPLES}/native_hole_stock.ocad.d")).unwrap();
    doc.assertions = vec![light(0.035)];
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("stock.ocad.d");
    write_expanded_dir(&path, &doc).unwrap();
    let path = path.to_str().unwrap().to_string();
    (dir, path)
}

fn light(max_kg: f64) -> Assertion {
    Assertion::new(
        "assertion:light",
        "Light",
        AssertionSeverity::Required,
        AssertionKind::MassRange {
            min_kg: 0.0,
            max_kg,
        },
    )
}

fn doc(path: &str) -> OcadDocument {
    read_ocad(path).unwrap()
}

fn request(path: &str, patch: &Value) -> ProposalRequest {
    let doc = doc(path);
    ProposalRequest {
        document_id: doc.metadata.id.as_str().into(),
        revision: feature_tree(&doc).unwrap().revision,
        source: ProposalSource::Text {
            text: patch.to_string(),
        },
    }
}

fn review(path: &str, patch: &Value) -> ProposalReview {
    review_document_proposal(path, &request(path, patch)).unwrap()
}

fn accepted(review: &ProposalReview) -> ProposalApply {
    ProposalApply {
        document_id: review.document_id.clone(),
        revision: review.revision.clone(),
        patch: review.patch.clone(),
    }
}

fn height(expr: &str) -> Value {
    json!({"type": "set_parameter", "id": "param:stock_height", "expr": expr})
}

#[test]
fn a_good_proposal_is_shown_applied_and_undone() {
    let (dir, path) = stock();
    let before = doc(&path);
    // 40 x 30 x 1 mm at 2700 kg/m3 is 0.00324 kg.
    let patch = json!({
        "intent": "Make it lower",
        "expected_effects": [{"type": "mass_delta_kg", "min": -0.0033, "max": -0.0032}],
        "operations": [height("9 mm")],
    });
    let shown = review(&path, &patch);
    assert!(shown.problems.is_empty(), "{:?}", shown.problems);
    assert_eq!(shown.patch.intent.as_deref(), Some("Make it lower"));
    assert_eq!(shown.changes, ["stock_height: 10 mm → 9 mm"]);
    let shape = shown.shape.as_ref().unwrap();
    assert_eq!(
        (shape.unchanged_mm3, shape.added_mm3, shape.removed_mm3),
        (10800.0, 0.0, 1200.0)
    );
    assert_eq!(shape.views.len(), 4);
    assert!(shown.conditions[0].passed && shown.effects[0].passed);
    assert_eq!(doc(&path), before);

    // The same patch from a file is the same proposal.
    let file = dir.path().join("proposal.json");
    std::fs::write(&file, patch.to_string()).unwrap();
    let mut from_file = request(&path, &patch);
    from_file.source = ProposalSource::File {
        path: file.to_str().unwrap().into(),
    };
    assert_eq!(review_document_proposal(&path, &from_file).unwrap(), shown);

    let result = apply_document_proposal(&path, &accepted(&shown), None).unwrap();
    let expr = |path: &str| {
        doc(path)
            .parameters
            .get("param:stock_height")
            .unwrap()
            .expr
            .clone()
    };
    assert_eq!(expr(&path), "9 mm");
    // The reviewed document is gone, so the review cannot be applied twice.
    assert!(apply_document_proposal(&path, &accepted(&shown), None).is_err());
    undo_document_with_history(&path, result.history.history).unwrap();
    assert_eq!(expr(&path), "10 mm");
}

#[test]
fn a_proposal_that_breaks_a_condition_or_a_promise_is_shown_but_not_applied() {
    let (_dir, path) = stock();
    let before = doc(&path);
    let heavy = json!({"operations": [height("12 mm")]});
    let boastful = json!({
        "expected_effects": [{"type": "mass_delta_kg", "min": -0.02, "max": -0.01}],
        "operations": [height("9 mm")],
    });
    for (patch, reason) in [
        (heavy, "Light: mass at most 0.035 kg, but it is 0.03888 kg"),
        (boastful, "Promised but not so: Mass delta is between"),
    ] {
        let shown = review(&path, &patch);
        assert_eq!(shown.problems.len(), 1);
        assert!(shown.problems[0].contains(reason), "{:?}", shown.problems);
        assert!(shown.shape.is_some());
        let error = apply_document_proposal(&path, &accepted(&shown), None).unwrap_err();
        assert!(error.to_string().contains(reason), "{error}");
    }
    assert_eq!(doc(&path), before);
}

#[test]
fn a_dropped_or_loosened_condition_is_named_with_the_value_it_would_have() {
    let (_dir, path) = stock();
    let remove = json!({"type": "remove_assertion", "id": "assertion:light"});
    let mut looser = serde_json::to_value(light(1.0)).unwrap();
    looser["id"] = json!("assertion:looser");
    let add = json!({"type": "add_assertion", "assertion": looser});
    for operations in [
        json!([remove, height("12 mm")]),
        json!([remove, height("12 mm"), add]),
    ] {
        let shown = review(&path, &json!({"operations": operations}));
        assert!(shown.problems.is_empty());
        assert_eq!(shown.removed_conditions.len(), 1);
        let dropped = &shown.removed_conditions[0];
        assert!(!dropped.passed);
        assert_eq!(dropped.rule, "mass at most 0.035 kg");
        assert_eq!(dropped.measured.as_deref(), Some("0.03888 kg"));
    }
}

#[test]
fn proposals_that_do_not_fit_are_refused() {
    let (_dir, path) = stock();
    let before = doc(&path);
    for (patch, reason) in [
        (json!({"operations": "none"}), "not a DesignPatch"),
        (json!({"operations": [height("0 mm")]}), "extrude length"),
        (
            json!({"operations": [{"type": "set_parameter", "id": "param:none", "expr": "1 mm"}]}),
            "param:none",
        ),
        (
            json!({
                "preconditions": [{"type": "parameter_expr_equals", "id": "param:stock_height", "expr": "11 mm"}],
                "operations": [height("9 mm")],
            }),
            "param:stock_height",
        ),
    ] {
        let error = review_document_proposal(&path, &request(&path, &patch)).unwrap_err();
        assert!(error.to_string().contains(reason), "{error}");
    }
    let good = json!({"operations": [height("9 mm")]});
    let mut stale = request(&path, &good);
    stale.revision = "old".into();
    assert!(review_document_proposal(&path, &stale).is_err());
    let mut missing = request(&path, &good);
    missing.source = ProposalSource::File {
        path: format!("{path}/none.json"),
    };
    assert!(review_document_proposal(&path, &missing).is_err());
    let assembly = format!("{EXAMPLES}/six_axis_arm.ocad.d");
    assert!(review_document_proposal(&assembly, &request(&path, &good)).is_err());
    assert_eq!(doc(&path), before);
}

#[test]
fn a_proposal_for_an_empty_part_has_no_picture_and_says_why() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("empty.ocad.d");
    let mut empty = read_ocad(format!("{EXAMPLES}/native_hole_stock.ocad.d")).unwrap();
    let id = &empty.metadata.id;
    empty = OcadDocument::new(opencad_core::DocumentMetadata::new(id.clone(), "Empty"));
    write_expanded_dir(&path, &empty).unwrap();
    let text = std::fs::read_to_string(format!(
        "{EXAMPLES}/agent/create_native_hole_stock_patch.json"
    ))
    .unwrap();
    let patch: Value = serde_json::from_str(&text).unwrap();
    let path = path.to_str().unwrap();
    let shown = review(path, &patch);
    assert!(shown.shape.is_none());
    let reason = shown.shape_unavailable.as_deref().unwrap();
    assert!(
        reason.contains("current part has no solid body"),
        "{reason}"
    );
    apply_document_proposal(path, &accepted(&shown), None).unwrap();
    assert!(!doc(path).feature_nodes.is_empty());
}
