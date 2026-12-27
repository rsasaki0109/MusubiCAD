//! MCAD-P17-055: cuts that miss inside the parts of an assembly are named.

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use opencad_desktop::libraries::{inspect_libraries, pin_library};
use opencad_desktop::library_insert::{plan_document_library_insert, LibraryInsert};
use opencad_desktop::library_override::{plan_document_library_override, LibraryOverride};
use serde_json::{json, Value};

const MISSED: &str = "feature 'feature:hole_mount' removes nothing from 'feature:extrude_base'";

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

/// The library example, with the width of its bracket exposed too. The hole
/// keeps its place 40 mm from the left side, so 30 mm is too narrow for it.
fn assembly(dir: &Path) -> PathBuf {
    let path = dir.join("brackets.ocad.d");
    let example = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    copy_dir(&example.join("library_brackets.ocad.d"), &path);
    let manifest = path.join("libs/basic/library.ocad-lib.json");
    let mut library: Value = serde_json::from_slice(&fs::read(&manifest).unwrap()).unwrap();
    library["entries"][0]["exposed_parameters"]
        .as_array_mut()
        .unwrap()
        .push(json!({ "name": "width", "unit": "length", "min": "20 mm", "max": "90 mm" }));
    fs::write(&manifest, serde_json::to_vec_pretty(&library).unwrap()).unwrap();
    pin_library(&path, "basic").unwrap();
    path
}

fn narrow(instance: &str) -> Value {
    json!({ "operations": [{
        "type": "set_instance_parameter_override",
        "instance_id": instance, "name": "width", "value": "30 mm"
    }] })
}

fn apply(path: &Path, patch: &Value) {
    let mut doc = opencad_file::read_ocad(path).unwrap();
    let patch = serde_json::from_value(patch.clone()).unwrap();
    opencad_file::apply_patch_to_document(&mut doc, &patch).unwrap();
    opencad_file::write_ocad(path, &doc).unwrap();
}

fn musubicad(args: &[&str]) -> Output {
    let output = Command::new(env!("CARGO_BIN_EXE_musubicad"))
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    output
}

fn call(method: &str, params: Value) -> Value {
    let request = json!({ "jsonrpc": "2.0", "id": "1", "method": method, "params": params });
    let mut child = Command::new(env!("CARGO_BIN_EXE_musubicad"))
        .arg("agent")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    writeln!(child.stdin.take().unwrap(), "{request}").unwrap();
    let output = child.wait_with_output().unwrap();
    let response: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(response["error"].is_null(), "{response}");
    response["result"].clone()
}

#[test]
fn regeneration_names_the_instances_whose_cut_misses() {
    let dir = tempfile::tempdir().unwrap();
    let path = assembly(dir.path());
    let text = path.to_str().unwrap();
    let output = musubicad(&["regen", text]);
    assert!(output.stderr.is_empty(), "{output:?}");
    let clean = call("opencad.regen_document", json!({ "path": text }));
    assert!(clean.get("warnings").is_none(), "{clean}");

    apply(&path, &narrow("instance:right"));
    let output = musubicad(&["regen", text]);
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(
        stderr.starts_with(&format!("warning: instance 'instance:right': {MISSED}")),
        "{stderr}"
    );
    let result = call("opencad.regen_document", json!({ "path": text }));
    assert_eq!(result["warnings"].as_array().unwrap().len(), 1, "{result}");
    assert_eq!(result["warnings"][0]["code"], "cut_removes_nothing");
    assert_eq!(result["warnings"][0]["target_id"], "instance:right");

    // Both instances share one message, and the panel lists the same.
    apply(&path, &narrow("instance:left"));
    let result = call("opencad.regen_document", json!({ "path": text }));
    assert_eq!(result["warnings"].as_array().unwrap().len(), 1, "{result}");
    let message = result["warnings"][0]["message"].as_str().unwrap();
    assert!(
        message.starts_with("instances 'instance:left', 'instance:right': "),
        "{message}"
    );
    let panel = opencad_desktop::load_view_data(text).unwrap().warnings;
    assert!(panel.iter().any(|w| w.message == message), "{panel:?}");
}

#[test]
fn a_verified_patch_reports_only_what_it_brings() {
    let dir = tempfile::tempdir().unwrap();
    let path = assembly(dir.path());
    let edit = |patch: &Value| {
        let params = json!({ "path": path, "patch": patch });
        call("opencad.patch_apply_document", params).clone()
    };
    let first = edit(&narrow("instance:right"));
    let warnings = first["warnings"].as_array().unwrap();
    assert_eq!(warnings.len(), 1, "{first}");
    assert_eq!(warnings[0]["target_id"], "instance:right");

    // Now that it is there, another edit names only the other instance.
    let second = edit(&narrow("instance:left"));
    let warnings = second["warnings"].as_array().unwrap();
    assert_eq!(warnings.len(), 1, "{second}");
    let message = warnings[0]["message"].as_str().unwrap();
    assert!(
        message.starts_with("instance 'instance:left': "),
        "{message}"
    );
}

/// Parts of a nested assembly are named by their path; many are counted.
#[test]
fn nested_parts_are_named_by_their_path() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("nested.ocad.d");
    let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    copy_dir(&examples.join("bom_nested_assembly.ocad.d"), &path);
    let child = path.join("parts/pair.ocad.d");
    copy_dir(&examples.join("assembly_two_brackets.ocad.d"), &child);
    let mut doc = opencad_file::read_ocad(&path).unwrap();
    let pair = opencad_file::read_ocad(&child).unwrap().metadata.id;
    let model = doc.assembly.as_mut().unwrap();
    let sub = model
        .components
        .iter_mut()
        .find(|c| c.id.as_str() == "component:sub")
        .unwrap();
    sub.source_path = "parts/pair.ocad.d".into();
    sub.source_doc = pair;
    opencad_file::write_ocad(&path, &doc).unwrap();
    let narrow = json!({ "operations": [
        { "type": "set_parameter", "id": "param:width", "expr": "30 mm" }
    ] });
    apply(&child.join("parts/bracket.ocad.d"), &narrow);

    let result = call("opencad.regen_document", json!({ "path": path }));
    let warnings = result["warnings"].as_array().unwrap();
    assert_eq!(warnings.len(), 1, "{result}");
    let message = warnings[0]["message"].as_str().unwrap();
    assert!(
        message.starts_with("instances 'instance:left/instance:"),
        "{message}"
    );
    assert!(
        message.contains(&format!(" and 1 more: {MISSED}")),
        "{message}"
    );
}

#[test]
fn library_reviews_warn_before_the_part_is_placed() {
    let dir = tempfile::tempdir().unwrap();
    let path = assembly(dir.path());
    let revision = inspect_libraries(&path).unwrap().revision;
    let edit = |value: &str| LibraryOverride {
        revision: revision.clone(),
        instance: "instance:left".into(),
        name: "width".into(),
        value: Some(value.into()),
    };
    let plan = plan_document_library_override(&path, &edit("30 mm")).unwrap();
    assert_eq!(plan.warnings.len(), 1, "{:?}", plan.warnings);
    assert!(plan.warnings[0].message.contains(MISSED));
    let plan = plan_document_library_override(&path, &edit("70 mm")).unwrap();
    assert_eq!(plan.warnings, []);

    let insert = |width: &str| LibraryInsert {
        revision: revision.clone(),
        reference: "basic:bracket".into(),
        name: "Third".into(),
        translation: ["0 mm".into(), "100 mm".into(), "0 mm".into()],
        rotation: None,
        parameter_overrides: BTreeMap::from([("width".to_string(), width.to_string())]),
    };
    let plan = plan_document_library_insert(&path, &insert("30 mm")).unwrap();
    assert_eq!(plan.warnings.len(), 1, "{:?}", plan.warnings);
    assert_eq!(
        plan.warnings[0].target_id.as_deref(),
        Some(plan.instance_id.as_str())
    );
    let plan = plan_document_library_insert(&path, &insert("80 mm")).unwrap();
    assert_eq!(plan.warnings, []);
}
