//! MCAD-P19-003: verified library part inserts (ADR-114 §3). OCCT-backed.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use opencad_desktop::libraries::inspect_libraries;
use opencad_desktop::library_insert::{
    apply_document_library_insert, plan_document_library_insert, LibraryInsert,
};
use opencad_file::{read_ocad, write_ocad, DocumentHistory};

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

/// A writable copy of `fastened_plate`.
fn plate_copy() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("fastened_plate.ocad.d");
    copy_dir(&example("fastened_plate.ocad.d"), &path);
    (dir, path)
}

fn revision(path: &Path) -> String {
    inspect_libraries(path).unwrap().revision
}

fn screw(path: &Path, translation: [&str; 3], rotation: Option<[&str; 3]>) -> LibraryInsert {
    LibraryInsert {
        revision: revision(path),
        reference: "fasteners:iso4762_screw".into(),
        name: "Screw 5".into(),
        translation: translation.map(str::to_string),
        rotation: rotation.map(|r| r.map(str::to_string)),
        parameter_overrides: BTreeMap::new(),
    }
}

/// Socket head cap screw of the example library: a head of radius 0.75 d and
/// height d, and a shank of diameter d and length L.
fn screw_volume_m3(d: f64, length: f64) -> f64 {
    std::f64::consts::PI / 4.0 * (2.25 * d * d * d + d * d * length)
}

fn near(a: f64, b: f64, tol: f64) -> bool {
    (a - b).abs() <= tol
}

#[test]
fn half_turn_insert_reuses_the_screw_component_and_joins_its_line() {
    let path = example("fastened_plate.ocad.d");
    let insert = screw(
        &path,
        ["90 mm", "10 mm", "9 mm"],
        Some(["180 deg", "0 deg", "0 deg"]),
    );
    let plan = plan_document_library_insert(&path, &insert).unwrap();
    assert_eq!(plan.component_id, "component:screw");
    assert!(plan.reuses_component);
    assert_eq!(plan.instance_id, "instance:iso4762_screw");
    assert_eq!(plan.patch.operations.len(), 1);
    assert_eq!(
        plan.placement.rotation,
        [[1.0, 0.0, 0.0], [0.0, -1.0, 0.0], [0.0, 0.0, -1.0]]
    );
    let d = 0.003;
    let length = 0.010;
    assert!(
        near(plan.volume_m3, screw_volume_m3(d, length), 1e-11),
        "{}",
        plan.volume_m3
    );

    // Head radius 0.75 d about the axis at (90 mm, 10 mm); the head rests at
    // z = 9 mm and the shank points down, d + L in total.
    let tol = 1e-6;
    assert!(
        near(plan.bounds_min_m[0], 0.090 - 0.75 * d, tol),
        "{:?}",
        plan.bounds_min_m
    );
    assert!(
        near(plan.bounds_max_m[0], 0.090 + 0.75 * d, tol),
        "{:?}",
        plan.bounds_max_m
    );
    assert!(near(plan.bounds_min_m[1], 0.010 - 0.75 * d, tol));
    assert!(near(plan.bounds_max_m[1], 0.010 + 0.75 * d, tol));
    assert!(near(
        plan.bounds_max_m[2] - plan.bounds_min_m[2],
        d + length,
        tol
    ));

    assert_eq!(plan.bom_line.quantity_before, 2);
    assert_eq!(plan.bom_line.quantity_after, 3);
    assert!(plan.bom_line.parameter_overrides.is_empty());
}

#[test]
fn quarter_turn_about_y_lays_the_screw_along_x() {
    let path = example("fastened_plate.ocad.d");
    let insert = screw(
        &path,
        ["0 mm", "60 mm", "20 mm"],
        Some(["0 deg", "90 deg", "0 deg"]),
    );
    let plan = plan_document_library_insert(&path, &insert).unwrap();
    let d = 0.003;
    let length = 0.010;
    let tol = 1e-6;
    let size = |axis: usize| plan.bounds_max_m[axis] - plan.bounds_min_m[axis];
    assert!(
        near(size(0), d + length, tol),
        "{:?} {:?}",
        plan.bounds_min_m,
        plan.bounds_max_m
    );
    assert!(near(size(1), 1.5 * d, tol));
    assert!(near(size(2), 1.5 * d, tol));
    assert!(near(
        (plan.bounds_min_m[2] + plan.bounds_max_m[2]) / 2.0,
        0.020,
        tol
    ));
}

#[test]
fn overrides_choose_the_bom_line() {
    let path = example("fastened_plate.ocad.d");
    let mut insert = screw(&path, ["90 mm", "30 mm", "9 mm"], None);
    insert.parameter_overrides = BTreeMap::from([("length".to_string(), "12 mm".to_string())]);
    let plan = plan_document_library_insert(&path, &insert).unwrap();
    assert_eq!(
        (plan.bom_line.quantity_before, plan.bom_line.quantity_after),
        (2, 3)
    );
    assert!(near(plan.volume_m3, screw_volume_m3(0.003, 0.012), 1e-11));

    insert.parameter_overrides = BTreeMap::from([("length".to_string(), "16 mm".to_string())]);
    let plan = plan_document_library_insert(&path, &insert).unwrap();
    assert_eq!(
        (plan.bom_line.quantity_before, plan.bom_line.quantity_after),
        (0, 1)
    );
}

#[test]
fn an_assembly_without_the_component_gains_one_with_a_free_id() {
    let (_dir, path) = plate_copy();
    let mut doc = read_ocad(&path).unwrap();
    let model = doc.assembly.as_mut().unwrap();
    model
        .instances
        .retain(|i| i.component.as_str() != "component:screw");
    model
        .components
        .retain(|c| c.id.as_str() != "component:screw");
    // Occupy the natural ID with an unrelated instance name to prove the
    // search covers every ID in the model.
    model.instances[0].id = opencad_core::InstanceId::new("instance:iso4762_screw").unwrap();
    write_ocad(&path, &doc).unwrap();

    let plan = plan_document_library_insert(&path, &screw(&path, ["10 mm", "10 mm", "9 mm"], None))
        .unwrap();
    assert!(!plan.reuses_component);
    assert_eq!(plan.component_id, "component:iso4762_screw");
    assert_eq!(plan.instance_id, "instance:iso4762_screw_2");
    assert_eq!(plan.patch.operations.len(), 2);
    assert_eq!(
        (plan.bom_line.quantity_before, plan.bom_line.quantity_after),
        (0, 1)
    );
}

#[test]
fn bad_intents_are_refused_without_writing() {
    let (_dir, path) = plate_copy();
    let before = fs::read(path.join("graph/assemblies.json")).unwrap();
    let base = screw(&path, ["90 mm", "10 mm", "9 mm"], None);
    let refusal = |insert: &LibraryInsert| {
        plan_document_library_insert(&path, insert)
            .unwrap_err()
            .to_string()
    };

    let mut stale = base.clone();
    stale.revision = "0".repeat(64);
    assert!(refusal(&stale).contains("changed since it was inspected"));

    let mut unexposed = base.clone();
    unexposed.parameter_overrides = BTreeMap::from([("head_k".into(), "3 mm".into())]);
    assert!(refusal(&unexposed).contains("does not expose"));

    let mut out_of_range = base.clone();
    out_of_range.parameter_overrides = BTreeMap::from([("length".into(), "50 mm".into())]);
    assert!(refusal(&out_of_range).contains("outside"));

    let mut not_literal = base.clone();
    not_literal.parameter_overrides = BTreeMap::from([("length".into(), "length * 2".into())]);
    assert!(plan_document_library_insert(&path, &not_literal).is_err());

    let mut unnamed = base.clone();
    unnamed.name = "  ".into();
    assert!(refusal(&unnamed).contains("name"));

    let mut unknown = base.clone();
    unknown.reference = "fasteners:hex_nut".into();
    assert!(plan_document_library_insert(&path, &unknown).is_err());

    // Apply refuses the same way and leaves the file untouched.
    assert!(apply_document_library_insert(&path, &stale, None).is_err());
    assert_eq!(
        fs::read(path.join("graph/assemblies.json")).unwrap(),
        before
    );

    // A tampered library entry fails its checksums and is refused.
    let entry_doc = path.join("libs/fasteners/iso4762_screw.ocad.d/graph/parameters.json");
    let mut text = fs::read_to_string(&entry_doc).unwrap();
    text.push(' ');
    fs::write(&entry_doc, text).unwrap();
    let tampered = screw(&path, ["90 mm", "10 mm", "9 mm"], None);
    let err = plan_document_library_insert(&path, &tampered)
        .unwrap_err()
        .to_string();
    assert!(err.contains("checksum"), "{err}");
    assert!(apply_document_library_insert(&path, &tampered, None).is_err());
    assert_eq!(
        fs::read(path.join("graph/assemblies.json")).unwrap(),
        before
    );
}

#[test]
fn part_documents_are_refused() {
    let path = example("bracket.ocad.d");
    let insert = LibraryInsert {
        revision: String::new(),
        reference: "basic:bracket".into(),
        name: "B".into(),
        translation: ["0 mm", "0 mm", "0 mm"].map(str::to_string),
        rotation: None,
        parameter_overrides: BTreeMap::new(),
    };
    let err = plan_document_library_insert(&path, &insert).unwrap_err();
    assert!(err.to_string().contains("assembly documents only"), "{err}");
}

#[test]
fn apply_writes_one_instance_and_undo_restores_the_source() {
    let (_dir, path) = plate_copy();
    let original = read_ocad(&path).unwrap();
    let insert = screw(
        &path,
        ["90 mm", "10 mm", "9 mm"],
        Some(["180 deg", "0 deg", "0 deg"]),
    );
    let result = apply_document_library_insert(&path, &insert, None).unwrap();
    assert!(result.history.can_undo);
    assert_eq!(result.revision, revision(&path));
    assert_ne!(result.revision, insert.revision);

    let written = read_ocad(&path).unwrap();
    let model = written.assembly.as_ref().unwrap();
    let added = model
        .instances
        .iter()
        .find(|i| i.id.as_str() == "instance:iso4762_screw")
        .expect("inserted instance");
    assert_eq!(added.name, "Screw 5");
    assert_eq!(added.component.as_str(), "component:screw");
    assert_eq!(
        model.instances.len(),
        original.assembly.as_ref().unwrap().instances.len() + 1
    );

    // The old revision is now stale, so the same intent cannot apply twice.
    assert!(apply_document_library_insert(&path, &insert, None).is_err());

    let mut history: DocumentHistory = result.history.history.clone();
    let mut doc = written.clone();
    history.undo(&mut doc).unwrap();
    assert_eq!(doc.assembly, original.assembly);
}

#[test]
fn desktop_undo_and_redo_accept_assembly_library_edits() {
    // The Tauri Undo/Redo buttons call these helpers; they must handle an
    // assembly, not only parts.
    use opencad_desktop::{redo_document_with_history, undo_document_with_history};
    let (_dir, path) = plate_copy();
    let original = read_ocad(&path).unwrap();
    let insert = screw(
        &path,
        ["90 mm", "10 mm", "9 mm"],
        Some(["180 deg", "0 deg", "0 deg"]),
    );
    let result = apply_document_library_insert(&path, &insert, None).unwrap();
    let inserted = read_ocad(&path).unwrap();
    let text = path.to_str().unwrap();

    let undone = undo_document_with_history(text, result.history.history.clone()).unwrap();
    assert!(undone.can_redo);
    assert_eq!(read_ocad(&path).unwrap().assembly, original.assembly);
    let redone = redo_document_with_history(text, undone.history).unwrap();
    assert!(redone.can_undo);
    assert_eq!(read_ocad(&path).unwrap().assembly, inserted.assembly);
}
