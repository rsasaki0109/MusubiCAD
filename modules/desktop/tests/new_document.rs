//! Empty document creation (MCAD-P15-018).

use opencad_core::DocumentKind;
use opencad_desktop::new_document::{
    create_empty_document, create_empty_part, document_id_for_name, NewDocument,
};
use opencad_file::{read_ocad, OcadDocument};

fn request(path: &std::path::Path, kind: DocumentKind) -> NewDocument {
    NewDocument {
        path: path.to_string_lossy().into_owned(),
        kind,
        document_id: None,
        name: "Motor plate 2".into(),
    }
}

fn is_empty(doc: &OcadDocument) -> bool {
    doc.sketches.is_empty() && doc.feature_nodes.is_empty() && doc.assertions.is_empty()
}

#[test]
fn ids_are_valid_deterministic_and_keep_other_scripts_apart() {
    let id = |name: &str| document_id_for_name(name).unwrap().as_str().to_string();
    assert_eq!(id("Motor plate 2"), "doc:motor_plate_2");
    assert_eq!(id("  A--B/c  "), "doc:a_b_c");
    // Independent SHA-256 prefix: printf 'フランジ' | sha256sum.
    assert_eq!(id("フランジ"), "doc:document_16dac80c");
    assert_ne!(id("Plate 上"), id("Plate 下"));
    assert!(id("Plate 上").starts_with("doc:plate_"));
    assert!(id("!!!").starts_with("doc:document_"));
}

#[test]
fn every_kind_and_container_is_created_empty_and_reopens() {
    let dir = tempfile::tempdir().unwrap();
    for kind in [
        DocumentKind::Part,
        DocumentKind::Assembly,
        DocumentKind::Drawing,
    ] {
        for extension in ["ocad", "ocad.d"] {
            let path = dir.path().join(format!("nested/{kind:?}.{extension}"));
            let created = create_empty_document(&request(&path, kind)).unwrap();
            assert_eq!(created.document_id, "doc:motor_plate_2");
            let doc = read_ocad(&created.created).unwrap();
            assert_eq!((doc.metadata.kind, is_empty(&doc)), (kind, true));
            assert_eq!(doc.metadata.name, "Motor plate 2");
        }
    }
}

#[test]
fn existing_targets_are_never_touched() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("kept.ocad.d");
    std::fs::create_dir(&folder).unwrap();
    std::fs::write(folder.join("note.txt"), "mine").unwrap();
    let file = dir.path().join("kept.ocad");
    std::fs::write(&file, "mine").unwrap();
    for path in [&folder, &file] {
        let error = create_empty_document(&request(path, DocumentKind::Part)).unwrap_err();
        assert!(error.to_string().contains("never overwrites"), "{error}");
    }
    // An empty folder is also somebody's folder.
    let empty = dir.path().join("empty.ocad.d");
    std::fs::create_dir(&empty).unwrap();
    assert!(create_empty_part(&empty.to_string_lossy(), "X").is_err());
    assert_eq!(std::fs::read_dir(&empty).unwrap().count(), 0);
    assert_eq!(std::fs::read(&file).unwrap(), b"mine");
    assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 1);
}

#[test]
fn desktop_parts_get_the_folder_extension_and_bad_input_writes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let at = |name: &str| dir.path().join(name).to_string_lossy().into_owned();
    for (chosen, written) in [
        ("a", "a.ocad.d"),
        ("b.ocad", "b.ocad.d"),
        ("c.ocad.d", "c.ocad.d"),
        ("d.v2", "d.v2.ocad.d"),
        ("e.ocad.d/", "e.ocad.d"),
    ] {
        let created = create_empty_part(&at(chosen), " Flange ").unwrap();
        assert_eq!(created.created, at(written));
        assert_eq!(created.name, "Flange");
        assert!(is_empty(&read_ocad(&created.created).unwrap()));
    }
    // The completed path is checked, not only the one that was typed.
    assert!(create_empty_part(&at("a"), "Again").is_err());
    let before = std::fs::read_dir(dir.path()).unwrap().count();
    for (path, name) in [("x", ""), ("x", "  "), ("x", "a\nb"), (".ocad.d", "X")] {
        assert!(create_empty_part(&at(path), name).is_err(), "{path} {name}");
    }
    assert!(create_empty_part("", "X").is_err());
    let mut bad = request(&dir.path().join("y.ocad.d"), DocumentKind::Part);
    bad.document_id = Some("feature:wrong".into());
    assert!(create_empty_document(&bad).is_err());
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), before);
}
