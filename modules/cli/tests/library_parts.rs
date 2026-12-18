//! MCAD-P18-004: library part components regenerate through the project
//! library table with OCCT, and a tampered library is refused.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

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

/// The path twin with the bracket's `thickness` parameter set to `value`.
fn path_twin_volume(dir: &Path, value: Option<&str>) -> f64 {
    let root = dir.join(format!(
        "twin_{}.ocad.d",
        value.unwrap_or("default").replace(' ', "_")
    ));
    copy_dir(&examples().join("assembly_two_brackets.ocad.d"), &root);
    if let Some(value) = value {
        let parameters = root.join("parts/bracket.ocad.d/graph/parameters.json");
        let mut json: Value =
            serde_json::from_str(&fs::read_to_string(&parameters).expect("parameters"))
                .expect("json");
        json["parameters"]["param:thickness"]["expr"] = Value::from(value);
        fs::write(&parameters, json.to_string()).expect("write");
    }
    regen_json(&root)["volume_m3"]
        .as_f64()
        .expect("twin volume")
}

#[test]
fn example_override_regenerates_each_instance_independently_with_occt() {
    let library = regen_json(&examples().join("library_brackets.ocad.d"));
    assert_eq!(
        library["regenerated"],
        serde_json::json!(["instance:left", "instance:right"])
    );
    let actual = library["volume_m3"].as_f64().expect("library volume");

    // Left keeps the 6 mm default; right overrides thickness to 12 mm. The
    // total is one bracket of each, measured from two path twins.
    let dir = tempfile::tempdir().expect("tempdir");
    let default = path_twin_volume(dir.path(), None);
    let thick = path_twin_volume(dir.path(), Some("12 mm"));
    assert!(thick > default * 1.5, "{thick} vs {default}");
    let expected = (default + thick) / 2.0;
    assert!(
        (actual - expected).abs() <= 1e-9 * expected,
        "library {actual} m^3, expected {expected} m^3"
    );
}

#[test]
fn out_of_range_override_fails_only_its_instance() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().join("library_brackets.ocad.d");
    copy_dir(&examples().join("library_brackets.ocad.d"), &root);
    let assemblies = root.join("graph/assemblies.json");
    let text = fs::read_to_string(&assemblies).expect("assemblies");
    fs::write(&assemblies, text.replace("\"12 mm\"", "\"20 mm\"")).expect("write");
    let result = regen_json(&root);
    assert_eq!(result["regenerated"], serde_json::json!(["instance:left"]));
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

fn agent(method: &str, params: Value) -> Value {
    let request =
        serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
    let mut process = Command::new(env!("CARGO_BIN_EXE_musubicad"))
        .arg("agent")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("agent");
    writeln!(process.stdin.take().expect("stdin"), "{request}").expect("write");
    let output = process.wait_with_output().expect("wait");
    assert!(output.status.success());
    serde_json::from_slice(&output.stdout).expect("json")
}

#[test]
fn override_patch_dry_runs_applies_and_regenerates_with_occt() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().join("library_brackets.ocad.d");
    copy_dir(&examples().join("library_brackets.ocad.d"), &root);
    let path = root.to_str().expect("path");
    let patch = serde_json::json!({"operations": [{
        "type": "set_instance_parameter_override",
        "instance_id": "instance:left",
        "name": "thickness",
        "value": "12 mm"
    }]});

    let dry = agent(
        "opencad.patch_dry_run_document",
        serde_json::json!({"path": path, "patch": patch, "verify": true}),
    );
    let report = &dry["result"];
    assert!(report.is_object(), "{dry}");
    let changes = report["diff"]["changes"].to_string();
    assert!(
        changes.contains("parameter_overrides.thickness"),
        "{changes}"
    );
    assert!(changes.contains("12 mm"), "{changes}");

    let applied = agent(
        "opencad.patch_apply_document",
        serde_json::json!({"path": path, "patch": patch}),
    );
    assert!(applied["error"].is_null(), "{applied}");
    // The edit is recorded in the document history and can be undone.
    assert_eq!(
        applied["result"]["can_undo"],
        Value::Bool(true),
        "{applied}"
    );
    let undo = &applied["result"]["history"]["undo"][0];
    assert_eq!(
        undo["after"]["assembly"]["instances"][0]["parameter_overrides"]["thickness"],
        "12 mm"
    );
    assert!(undo["before"]["assembly"]["instances"][0]["parameter_overrides"].is_null());

    // Both brackets are now 12 mm: twice the thick path twin's bracket.
    let thick = path_twin_volume(dir.path(), Some("12 mm"));
    let volume = regen_json(&root)["volume_m3"].as_f64().expect("volume");
    assert!(
        (volume - thick).abs() <= 1e-9 * thick,
        "{volume} m^3 vs {thick} m^3"
    );

    // A value the library does not admit fails verification in the dry run...
    let out_of_range = serde_json::json!({"operations": [{
        "type": "set_instance_parameter_override",
        "instance_id": "instance:left",
        "name": "thickness",
        "value": "20 mm"
    }]});
    let dry = agent(
        "opencad.patch_dry_run_document",
        serde_json::json!({"path": path, "patch": out_of_range, "verify": true}),
    );
    let verification = &dry["result"]["verification"];
    assert_eq!(verification["passed"], Value::Bool(false), "{dry}");
    assert!(
        verification["error"]
            .as_str()
            .is_some_and(|e| e.contains("outside 4 mm..12 mm")),
        "{dry}"
    );
    // ...and apply refuses it without writing.
    let before = fs::read(root.join("graph/assemblies.json")).expect("assemblies");
    let refused = agent(
        "opencad.patch_apply_document",
        serde_json::json!({"path": path, "patch": {"operations": [{
            "type": "set_instance_parameter_override",
            "instance_id": "instance:left",
            "name": "thickness",
            "value": "20 mm"
        }]}}),
    );
    assert!(refused["error"].is_object(), "{refused}");
    assert_eq!(
        before,
        fs::read(root.join("graph/assemblies.json")).expect("assemblies")
    );
}

fn bom(path: &Path, output: &Path) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_musubicad"))
        .args([
            "bom",
            path.to_str().expect("path"),
            "--output",
            output.to_str().expect("path"),
        ])
        .output()
        .expect("CLI")
}

/// MCAD-P18-007: library lines are grouped by entry, revision and sorted
/// overrides; JSON and CSV match the reviewed goldens byte for byte.
#[test]
fn library_bom_matches_goldens_and_groups_by_overrides() {
    let golden = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/golden");
    let dir = tempfile::tempdir().expect("tempdir");
    let example = examples().join("library_brackets.ocad.d");
    for extension in ["json", "csv"] {
        let output = dir.path().join(format!("bom.{extension}"));
        let run = bom(&example, &output);
        assert!(
            run.status.success(),
            "{}",
            String::from_utf8_lossy(&run.stderr)
        );
        assert_eq!(
            fs::read_to_string(&output).expect("output"),
            fs::read_to_string(golden.join(format!("library-brackets-bom.{extension}")))
                .expect("golden"),
            "{extension} BOM differs from its golden"
        );
    }
    let expected: Value = serde_json::from_str(
        &fs::read_to_string(golden.join("library-brackets-bom.json")).expect("golden"),
    )
    .expect("json");
    let response = agent(
        "opencad.bom_document",
        serde_json::json!({"path": example.to_str().expect("path")}),
    );
    assert_eq!(response["result"], expected, "{response}");

    // A third 12 mm bracket joins the 12 mm line; the default line is unchanged.
    let root = dir.path().join("library_brackets.ocad.d");
    copy_dir(&example, &root);
    let assemblies = root.join("graph/assemblies.json");
    let mut json: Value =
        serde_json::from_str(&fs::read_to_string(&assemblies).expect("assemblies")).expect("json");
    let instances = json["assembly"]["instances"]
        .as_array_mut()
        .expect("instances");
    let mut third = instances[1].clone();
    third["id"] = Value::from("instance:third");
    third["name"] = Value::from("Third Bracket");
    third["placement"]["transform"]["translation_m"][0] = Value::from(0.1);
    instances.push(third);
    fs::write(
        &assemblies,
        serde_json::to_string_pretty(&json).expect("json"),
    )
    .expect("write");
    let output = dir.path().join("grouped.json");
    let run = bom(&root, &output);
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    let grouped: Value =
        serde_json::from_str(&fs::read_to_string(&output).expect("output")).expect("json");
    assert_eq!(grouped["leaf_part_count"], 2);
    assert_eq!(grouped["leaf_instance_count"], 3);
    let lines: Vec<_> = grouped["rows"]
        .as_array()
        .expect("rows")
        .iter()
        .map(|row| {
            (
                row["library"]["parameter_overrides"]["thickness"].clone(),
                row["quantity"].clone(),
                row["instance_paths"].clone(),
            )
        })
        .collect();
    assert_eq!(
        lines,
        vec![
            (
                Value::Null,
                Value::from(1),
                serde_json::json!([["instance:left"]])
            ),
            (
                Value::from("12 mm"),
                Value::from(2),
                serde_json::json!([["instance:right"], ["instance:third"]])
            ),
        ]
    );
}

#[test]
fn library_bom_refuses_tampered_or_unconfigured_libraries() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().join("library_brackets.ocad.d");
    copy_dir(&examples().join("library_brackets.ocad.d"), &root);
    let features = root.join("libs/basic/bracket.ocad.d/graph/features.json");
    let text = fs::read_to_string(&features).expect("features");
    fs::write(&features, text.replace("0.", "1.")).expect("tamper");
    let output = dir.path().join("bom.json");
    let run = bom(&root, &output);
    assert!(!run.status.success());
    assert!(
        String::from_utf8_lossy(&run.stderr).contains("checksum"),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    fs::write(&features, text).expect("restore");
    fs::remove_file(root.join(LIBRARY_TABLE_FILE)).expect("remove table");
    let run = bom(&root, &output);
    assert!(!run.status.success());
    assert!(
        String::from_utf8_lossy(&run.stderr).contains("musubicad-lib-table.json"),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert!(!output.exists(), "a refused BOM writes nothing");
}
