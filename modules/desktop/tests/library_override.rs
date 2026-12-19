//! MCAD-P19-004: verified library override edits (ADR-114 §4). OCCT-backed.

use std::fs;
use std::path::{Path, PathBuf};

use opencad_desktop::libraries::inspect_libraries;
use opencad_desktop::library_override::{
    apply_document_library_override, plan_document_library_override, LibraryOverride,
};
use opencad_file::read_ocad;

fn example(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples")
        .join(name)
}

fn copy_dir(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), &target).unwrap();
        }
    }
}

fn plate_copy() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("fastened_plate.ocad.d");
    copy_dir(&example("fastened_plate.ocad.d"), &path);
    (dir, path)
}

fn edit(path: &Path, instance: &str, name: &str, value: Option<&str>) -> LibraryOverride {
    LibraryOverride {
        revision: inspect_libraries(path).unwrap().revision,
        instance: instance.into(),
        name: name.into(),
        value: value.map(str::to_string),
    }
}

/// The example screw: head radius 0.75 d and height d, shank length L.
fn screw_volume_m3(d: f64, length: f64) -> f64 {
    std::f64::consts::PI / 4.0 * (2.25 * d * d * d + d * d * length)
}

fn near(a: f64, b: f64, tol: f64) -> bool {
    (a - b).abs() <= tol
}

fn assemblies(path: &Path) -> Vec<u8> {
    fs::read(path.join("graph/assemblies.json")).unwrap()
}

#[test]
fn setting_a_length_moves_the_screw_between_bom_lines() {
    let path = example("fastened_plate.ocad.d");
    // screw_1 is a default M3x10; 12 mm moves it to the M3x12 line.
    let plan = plan_document_library_override(
        &path,
        &edit(&path, "instance:screw_1", "length", Some("12 mm")),
    )
    .unwrap();
    assert!(!plan.no_op);
    assert_eq!(plan.component_id, "component:screw");
    assert_eq!(plan.reference, "fasteners:iso4762_screw");
    assert_eq!(plan.patch.operations.len(), 1);
    let d = 0.003;
    assert!(near(
        plan.before.volume_m3.unwrap(),
        screw_volume_m3(d, 0.010),
        1e-11
    ));
    assert!(near(
        plan.after.volume_m3.unwrap(),
        screw_volume_m3(d, 0.012),
        1e-11
    ));
    // The head stays on the plate; the shank grows 2 mm downwards.
    let (b0, b1) = (
        plan.before.bounds_min_m.unwrap(),
        plan.before.bounds_max_m.unwrap(),
    );
    let (a0, a1) = (
        plan.after.bounds_min_m.unwrap(),
        plan.after.bounds_max_m.unwrap(),
    );
    assert!(near(a1[2], b1[2], 1e-6));
    assert!(near(b0[2] - a0[2], 0.002, 1e-6));
    assert!(near(a0[0], b0[0], 1e-6) && near(a1[0], b1[0], 1e-6));

    assert!(plan.bom_line_before.parameter_overrides.is_empty());
    assert_eq!(
        (
            plan.bom_line_before.quantity_before,
            plan.bom_line_before.quantity_after
        ),
        (2, 1)
    );
    assert_eq!(plan.bom_line_after.parameter_overrides["length"], "12 mm");
    assert_eq!(
        (
            plan.bom_line_after.quantity_before,
            plan.bom_line_after.quantity_after
        ),
        (2, 3)
    );
}

#[test]
fn removing_an_override_returns_to_the_default_line() {
    let path = example("fastened_plate.ocad.d");
    let plan =
        plan_document_library_override(&path, &edit(&path, "instance:screw_3", "length", None))
            .unwrap();
    assert!(!plan.no_op);
    assert!(near(
        plan.after.volume_m3.unwrap(),
        screw_volume_m3(0.003, 0.010),
        1e-11
    ));
    assert!(plan.after.parameter_overrides.is_empty());
    assert_eq!(
        (
            plan.bom_line_after.quantity_before,
            plan.bom_line_after.quantity_after
        ),
        (2, 3)
    );
}

#[test]
fn same_values_and_absent_overrides_are_no_ops() {
    let path = example("fastened_plate.ocad.d");
    for edit in [
        edit(&path, "instance:screw_3", "length", Some("12 mm")),
        edit(&path, "instance:screw_1", "length", None),
    ] {
        let plan = plan_document_library_override(&path, &edit).unwrap();
        assert!(plan.no_op, "{edit:?}");
        assert!(plan.patch.operations.is_empty());
        assert_eq!(plan.before, plan.after);
        assert_eq!(plan.bom_line_before, plan.bom_line_after);
    }
}

#[test]
fn set_replace_and_remove_apply_through_history() {
    let (_dir, path) = plate_copy();
    let original = read_ocad(&path).unwrap();

    let set = apply_document_library_override(
        &path,
        &edit(&path, "instance:screw_1", "nominal_d", Some("4 mm")),
        None,
    )
    .unwrap();
    assert!(set.history.can_undo);
    let replaced = apply_document_library_override(
        &path,
        &edit(&path, "instance:screw_1", "length", Some("16 mm")),
        Some(set.history.history.clone()),
    )
    .unwrap();
    assert!(near(
        replaced.plan.after.volume_m3.unwrap(),
        screw_volume_m3(0.004, 0.016),
        1e-11
    ));
    let removed = apply_document_library_override(
        &path,
        &edit(&path, "instance:screw_1", "nominal_d", None),
        Some(replaced.history.history.clone()),
    )
    .unwrap();
    let doc = read_ocad(&path).unwrap();
    let screw = doc
        .assembly
        .as_ref()
        .unwrap()
        .instances
        .iter()
        .find(|i| i.id.as_str() == "instance:screw_1")
        .unwrap()
        .clone();
    assert_eq!(
        screw.parameter_overrides,
        std::collections::BTreeMap::from([("length".to_string(), "16 mm".to_string())])
    );
    assert_eq!(removed.revision, inspect_libraries(&path).unwrap().revision);

    // A no-op writes nothing and keeps the history as it was.
    let before = assemblies(&path);
    let noop = apply_document_library_override(
        &path,
        &edit(&path, "instance:screw_1", "length", Some("16 mm")),
        Some(removed.history.history.clone()),
    )
    .unwrap();
    assert!(noop.plan.no_op);
    assert_eq!(noop.history.history, removed.history.history);
    assert_eq!(assemblies(&path), before);

    // Three undos restore the original assembly.
    let mut history = removed.history.history.clone();
    let mut current = doc;
    for _ in 0..3 {
        history.undo(&mut current).unwrap();
    }
    assert_eq!(current.assembly, original.assembly);
}

#[test]
fn bad_edits_are_refused_without_writing() {
    let (_dir, path) = plate_copy();
    let before = assemblies(&path);
    let refusal = |edit: LibraryOverride| {
        plan_document_library_override(&path, &edit)
            .unwrap_err()
            .to_string()
    };
    let mut stale = edit(&path, "instance:screw_1", "length", Some("12 mm"));
    stale.revision = "0".repeat(64);
    assert!(refusal(stale.clone()).contains("changed since it was inspected"));
    assert!(
        refusal(edit(&path, "instance:plate", "length", Some("12 mm")))
            .contains("not a library part")
    );
    assert!(refusal(edit(&path, "instance:nope", "length", Some("12 mm"))).contains("no instance"));
    assert!(
        refusal(edit(&path, "instance:screw_1", "head_k", Some("3 mm")))
            .contains("does not expose")
    );
    assert!(refusal(edit(&path, "instance:screw_1", "head_k", None)).contains("does not expose"));
    assert!(refusal(edit(&path, "instance:screw_1", "length", Some("40 mm"))).contains("outside"));
    assert!(
        refusal(edit(&path, "instance:screw_1", "nominal_d", Some("5 mm")))
            .contains("does not allow")
    );
    assert!(plan_document_library_override(
        &path,
        &edit(&path, "instance:screw_1", "length", Some("12"))
    )
    .is_err());
    assert!(apply_document_library_override(&path, &stale, None).is_err());
    assert_eq!(assemblies(&path), before);
}

#[test]
fn part_documents_are_refused() {
    let path = example("bracket.ocad.d");
    let edit = LibraryOverride {
        revision: String::new(),
        instance: "instance:a".into(),
        name: "length".into(),
        value: None,
    };
    let err = plan_document_library_override(&path, &edit).unwrap_err();
    assert!(err.to_string().contains("assembly documents only"), "{err}");
}
