//! ADR-153: conditions set in the app (integration test: requires OCCT).
use opencad_core::AssertionSeverity::{self, Advisory, Required};
use opencad_desktop::conditions::*;
use opencad_desktop::editor::feature_tree;
use opencad_desktop::{
    inspect_document_regeneration, set_document_parameter_with_history, undo_document_with_history,
};
use opencad_file::{read_ocad, write_expanded_dir, DocumentHistory, OcadDocument};

/// Fresh copy of the 40 x 30 x 10 mm stock: 12000 mm3, 0.0324 kg.
fn stock() -> (tempfile::TempDir, String) {
    let root = env!("CARGO_MANIFEST_DIR");
    let doc = read_ocad(format!("{root}/../../examples/native_hole_stock.ocad.d")).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("stock.ocad.d");
    write_expanded_dir(&path, &doc).unwrap();
    let path = path.to_str().unwrap().to_string();
    (dir, path)
}

fn doc(path: &str) -> OcadDocument {
    read_ocad(path).unwrap()
}

fn revision(doc: &OcadDocument) -> String {
    feature_tree(doc).unwrap().revision
}

fn request(path: &str, edit: ConditionEdit) -> ConditionRequest {
    let doc = doc(path);
    ConditionRequest {
        document_id: doc.metadata.id.as_str().into(),
        revision: revision(&doc),
        edit,
    }
}

fn add(
    path: &str,
    name: &str,
    severity: AssertionSeverity,
    rule: ConditionRule,
) -> ConditionRequest {
    let name = name.into();
    request(
        path,
        ConditionEdit::Add {
            name,
            severity,
            rule,
        },
    )
}

fn mass(max: &str) -> ConditionRule {
    ConditionRule::MassAtMost { max: max.into() }
}

fn size(x: &str, y: &str, z: &str) -> ConditionRule {
    let [x, y, z] = [x, y, z].map(String::from);
    ConditionRule::SizeWithin { x, y, z }
}

fn range(parameter: &str, min: &str, max: &str) -> ConditionRule {
    let [parameter, min, max] = [parameter, min, max].map(String::from);
    ConditionRule::LengthRange {
        parameter,
        min,
        max,
    }
}

fn apply(path: &str, request: &ConditionRequest) -> DocumentHistory {
    apply_document_condition_edit(path, request, None)
        .unwrap()
        .history
        .history
}

fn listed(path: &str) -> Vec<(String, bool, String, Option<String>)> {
    inspect_document_regeneration(path)
        .unwrap()
        .conditions
        .into_iter()
        .map(|c| (c.name, c.passed, c.rule, c.measured))
        .collect()
}

#[test]
fn conditions_are_reviewed_added_shown_and_removed() {
    let (_dir, path) = stock();
    let original = doc(&path);
    assert!(listed(&path).is_empty());

    let light = add(&path, "Light", Required, mass("35 g"));
    let plan = plan_document_condition_edit(&path, &light).unwrap();
    assert!(plan.condition.passed);
    assert_eq!(plan.condition.rule, "mass at most 0.035 kg");
    assert_eq!(plan.condition.measured.as_deref(), Some("0.0324 kg"));
    assert_eq!(doc(&path), original);

    apply(&path, &light);
    // Limits equal to the size are met: both include the boundary.
    apply(
        &path,
        &add(&path, "Fits", Required, size("40 mm", "3 cm", "10 mm")),
    );
    let height = range("stock_height", "5 mm", "10 mm");
    apply(&path, &add(&path, "Height", Advisory, height));
    let expected = [
        ("Light", "mass at most 0.035 kg", "0.0324 kg"),
        ("Fits", "size within 40 × 30 × 10 mm", "40 × 30 × 10 mm"),
        ("Height", "stock_height from 5 mm to 10 mm", "10 mm"),
    ];
    let rows = listed(&path);
    assert_eq!(rows.len(), expected.len());
    for ((name, passed, rule, measured), expected) in rows.iter().zip(expected) {
        assert!(passed);
        assert_eq!(
            (name.as_str(), rule.as_str(), measured.as_deref().unwrap()),
            expected
        );
    }

    let id = doc(&path).assertions[1].id.clone();
    apply(&path, &request(&path, ConditionEdit::Remove { id }));
    let names: Vec<_> = listed(&path).into_iter().map(|row| row.0).collect();
    assert_eq!(names, ["Light", "Height"]);
}

#[test]
fn a_change_that_breaks_a_required_condition_is_refused_with_its_reason() {
    let (_dir, path) = stock();
    apply(&path, &add(&path, "Light", Required, mass("0.035 kg")));
    apply(
        &path,
        &add(
            &path,
            "Low",
            Advisory,
            range("stock_height", "5 mm", "10 mm"),
        ),
    );
    let before = doc(&path);

    let error = set_document_parameter_with_history(&path, "param:stock_height", "12 mm", None)
        .unwrap_err()
        .to_string();
    // 40 x 30 x 12 mm at 2700 kg/m3.
    assert!(
        error.contains("Light: mass at most 0.035 kg, but it is 0.03888 kg"),
        "{error}"
    );
    assert!(!error.contains("Low"), "{error}");
    assert_eq!(doc(&path), before);

    // One that only reports lets the change through and shows it.
    set_document_parameter_with_history(&path, "param:stock_height", "10.5 mm", None).unwrap();
    let rows = listed(&path);
    assert!(rows[0].1 && !rows[1].1, "{rows:?}");
    assert_eq!(rows[1].3.as_deref(), Some("10.5 mm"));
}

#[test]
fn a_required_condition_that_is_not_met_cannot_be_added() {
    let (_dir, path) = stock();
    let before = doc(&path);
    for (rule, reason) in [
        (mass("30 g"), "mass at most 0.03 kg, but it is 0.0324 kg"),
        (
            size("40 mm", "30 mm", "9.99 mm"),
            "but it is 40 × 30 × 10 mm",
        ),
        (range("stock_height", "1 mm", "9 mm"), "but it is 10 mm"),
    ] {
        let wanted = add(&path, "Goal", Required, rule.clone());
        for error in [
            plan_document_condition_edit(&path, &wanted).unwrap_err(),
            apply_document_condition_edit(&path, &wanted, None).unwrap_err(),
        ] {
            assert!(error.to_string().contains(reason), "{error}");
        }
        let goal = add(&path, "Goal", Advisory, rule);
        let plan = plan_document_condition_edit(&path, &goal).unwrap();
        assert!(!plan.condition.passed);
    }
    assert_eq!(doc(&path), before);
}

#[test]
fn adding_can_be_undone() {
    let (_dir, path) = stock();
    let before = doc(&path);
    let history = apply(&path, &add(&path, "Light", Required, mass("35 g")));
    assert_eq!(doc(&path).assertions.len(), 1);
    undo_document_with_history(&path, history).unwrap();
    assert!(doc(&path).assertions.is_empty());
    assert_eq!(revision(&doc(&path)), revision(&before));
}

#[test]
fn unclear_limits_and_stale_requests_are_refused() {
    let (_dir, path) = stock();
    for rule in [
        mass("35"),
        mass("-1 kg"),
        mass("0 g"),
        mass("NaN kg"),
        mass("35 mg"),
        size("40", "30 mm", "10 mm"),
        size("0 mm", "30 mm", "10 mm"),
        size("40 mm", "30 mm", "stock_height"),
        range("stock_height", "20 mm", "10 mm"),
        range("stock_height", "1", "20 mm"),
        range("seat_angle", "1 mm", "20 mm"),
        range("nothing", "1 mm", "20 mm"),
    ] {
        let wanted = add(&path, "Limit", Advisory, rule.clone());
        assert!(
            plan_document_condition_edit(&path, &wanted).is_err(),
            "{rule:?}"
        );
    }
    let unnamed = add(&path, " ", Advisory, mass("1 kg"));
    assert!(plan_document_condition_edit(&path, &unnamed).is_err());
    let id = "assertion:none".into();
    let unknown = request(&path, ConditionEdit::Remove { id });
    assert!(plan_document_condition_edit(&path, &unknown).is_err());

    let stale = add(&path, "Light", Required, mass("35 g"));
    set_document_parameter_with_history(&path, "param:stock_height", "9 mm", None).unwrap();
    assert!(apply_document_condition_edit(&path, &stale, None).is_err());
    set_document_parameter_with_history(&path, "param:stock_height", "10 mm", None).unwrap();
    assert!(doc(&path).assertions.is_empty());
}

#[test]
fn a_condition_broken_outside_the_app_is_shown_and_can_be_removed() {
    let (_dir, path) = stock();
    apply(&path, &add(&path, "Light", Required, mass("35 g")));
    let write_height = |height| {
        let mut changed = doc(&path);
        let id = "param:stock_height";
        changed.parameters.set_expr(id, height).unwrap();
        write_expanded_dir(&path, &changed).unwrap();
        listed(&path).remove(0)
    };
    // Nothing is left to extrude, so there is no mass to compare.
    let unbuilt = write_height("0 mm");
    assert!(!unbuilt.1 && unbuilt.3.is_none(), "{unbuilt:?}");
    let heavy = write_height("12 mm");
    assert!(!heavy.1);
    assert_eq!(heavy.3.as_deref(), Some("0.03888 kg"));
    // It does not stop other conditions either.
    apply(
        &path,
        &add(&path, "Fits", Required, size("40 mm", "30 mm", "12 mm")),
    );
    let id = doc(&path).assertions[0].id.clone();
    apply(&path, &request(&path, ConditionEdit::Remove { id }));
    assert_eq!(listed(&path).len(), 1);
}
