//! MCAD-P18-004: library part components regenerate through the project
//! library table with OCCT, and a tampered library is refused.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use opencad_assembly::library::{LIBRARY_MANIFEST_FILE, LIBRARY_TABLE_FILE};
use opencad_assembly::{compute_library_revision, FsLibrarySource, LibraryManifest, LibraryTable};
use serde_json::Value;

fn examples() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples")
}

fn regen_json(path: &Path) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_musubicad"))
        .args(["regen", path.to_str().expect("path"), "--json"])
        .output()
        .expect("CLI");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).expect("json")
}

fn copy_dir(from: &Path, to: &Path) {
    fs::create_dir_all(to).expect("mkdir");
    for item in fs::read_dir(from).expect("read_dir") {
        let path = item.expect("item").path();
        let target = to.join(path.file_name().expect("name"));
        if path.is_dir() {
            copy_dir(&path, &target);
        } else {
            fs::copy(&path, &target).expect("copy");
        }
    }
}

#[test]
fn example_library_files_are_canonical_and_pinned() {
    let root = examples().join("library_brackets.ocad.d");
    let manifest_text =
        fs::read_to_string(root.join("libs/basic").join(LIBRARY_MANIFEST_FILE)).expect("manifest");
    let manifest = LibraryManifest::from_json(&manifest_text).expect("valid manifest");
    assert_eq!(
        manifest.to_canonical_json().expect("canonical"),
        manifest_text
    );
    let table_text = fs::read_to_string(root.join(LIBRARY_TABLE_FILE)).expect("table");
    let table = LibraryTable::from_json(&table_text).expect("valid table");
    assert_eq!(table.to_canonical_json().expect("canonical"), table_text);

    let source = FsLibrarySource::new(&root).expect("source");
    let (_, revision) = compute_library_revision(&source, "libs/basic").expect("revision");
    assert_eq!(
        table.libraries[0].revision,
        revision,
        "re-pin the example library to {}",
        revision.as_str()
    );
}

#[test]
fn example_library_assembly_regenerates_like_its_path_twin_with_occt() {
    let library = regen_json(&examples().join("library_brackets.ocad.d"));
    let path = regen_json(&examples().join("assembly_two_brackets.ocad.d"));
    assert_eq!(
        library["regenerated"],
        serde_json::json!(["instance:left", "instance:right"])
    );
    let a = library["volume_m3"].as_f64().expect("library volume");
    let b = path["volume_m3"].as_f64().expect("path volume");
    assert!(a > 0.0 && (a - b).abs() <= 1e-12, "{a} vs {b}");
}

#[test]
fn a_tampered_library_part_is_not_regenerated() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().join("library_brackets.ocad.d");
    copy_dir(&examples().join("library_brackets.ocad.d"), &root);
    let features = root.join("libs/basic/bracket.ocad.d/graph/features.json");
    let text = fs::read_to_string(&features).expect("features");
    fs::write(&features, text.replace("0.", "1.")).expect("tamper");
    let result = regen_json(&root);
    assert_eq!(result["regenerated"], serde_json::json!([]));
    assert!(result["volume_m3"].is_null());
}
