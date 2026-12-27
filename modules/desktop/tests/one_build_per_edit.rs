//! MCAD-P17-069: an edit builds its candidate part once, however many checks
//! follow (integration test: requires OCCT). Kernel calls are counted, not timed.
use opencad_desktop::editor::*;
use opencad_feature::FeatureRegistry;
use opencad_file::{read_ocad, DocumentHistory, OcadDocument};
use opencad_geometry::CountingGeometryKernel;
use opencad_kernel_occt::OcctGeometryKernel;

const PATTERN: &str = "feature:pcd_fasteners";

fn part() -> OcadDocument {
    let root = env!("CARGO_MANIFEST_DIR");
    read_ocad(format!("{root}/../../examples/robot_joint_actuator.ocad.d")).unwrap()
}

/// Kernel calls of one regeneration.
fn one_build(doc: &OcadDocument) -> u64 {
    let kernel = OcctGeometryKernel::new();
    let counting = CountingGeometryKernel::new(&kernel);
    let mut model = doc.clone().into_part_model();
    model
        .regenerate(
            &counting,
            &FeatureRegistry::with_defaults(),
            Some(&doc.parameters),
            Some(&doc.semantic_refs),
        )
        .unwrap();
    counting.call_count()
}

/// Calls to plan and to apply `edit`, and the volume it leaves.
fn calls(doc: &mut OcadDocument, edit: FeatureEdit) -> (u64, u64, f64) {
    let kernel = OcctGeometryKernel::new();
    let revision = feature_tree(doc).unwrap().revision;
    let counting = CountingGeometryKernel::new(&kernel);
    let plan = plan_feature_edit_with_kernel(doc, &revision, edit.clone(), &counting).unwrap();
    let planned = counting.call_count();
    let counting = CountingGeometryKernel::new(&kernel);
    let history = &mut DocumentHistory::default();
    let result = apply_feature_edit_with_kernel(doc, &revision, edit, history, &counting).unwrap();
    assert_eq!(result.evidence, plan.evidence);
    (
        planned,
        counting.call_count(),
        plan.evidence.volume_m3.unwrap(),
    )
}

#[test]
fn a_changed_size_builds_the_part_once() {
    let mut doc = part();
    let row = feature_tree(&doc)
        .unwrap()
        .rows
        .into_iter()
        .find(|r| r.feature_type == "extrude" && !r.fields.is_empty())
        .unwrap();
    let edit = FeatureEdit::SetExpression {
        id: row.id,
        field: row.fields[0].field.clone(),
        expr: format!("{} * 1.01", row.fields[0].expr),
    };
    let (planned, applied, volume) = calls(&mut doc, edit);
    let build = one_build(&doc);
    // Mass and bounding box come on top.
    assert!(
        planned <= build + 4,
        "{planned} calls, one build is {build}"
    );
    assert_eq!(applied, planned);
    let fresh = verify_editor_document_native(&doc).unwrap();
    assert!((fresh.volume_m3.unwrap() - volume).abs() < 1e-15);
}

#[test]
fn a_changed_count_builds_the_part_once() {
    let mut doc = part();
    let edit = FeatureEdit::SetCount {
        id: PATTERN.into(),
        count: 6,
    };
    let (planned, applied, _) = calls(&mut doc, edit);
    let build = one_build(&doc);
    // Each copy is placed, applied and measured once more for its own check.
    assert!(
        planned <= build + 30,
        "{planned} calls, one build is {build}"
    );
    assert!(planned < 2 * build, "{planned} calls, one build is {build}");
    assert_eq!(applied, planned);
}
