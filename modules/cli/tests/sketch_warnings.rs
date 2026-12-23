//! Sketch freedom warnings reach CLI users and agents (MCAD-P15-015).

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use serde_json::{json, Value};

/// Copy of the example bracket whose base outline lost one shape constraint.
fn loose_bracket(dir: &Path) -> PathBuf {
    let example = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/bracket.ocad.d");
    let mut doc = opencad_file::read_ocad(example).expect("bracket");
    let loosen = serde_json::from_value(json!({ "operations": [{
        "type": "remove_sketch_constraint",
        "sketch_id": "sketch:base",
        "constraint_id": "con:e1_vertical"
    }] }))
    .expect("patch");
    opencad_file::apply_patch_to_document(&mut doc, &loosen).expect("loosen");
    let path = dir.join("loose.ocad.d");
    opencad_file::write_ocad(&path, &doc).expect("write");
    path
}

fn musubicad(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_musubicad"))
        .args(args)
        .output()
        .expect("run musubicad")
}

fn call(method: &str, params: Value) -> Value {
    let request = json!({ "jsonrpc": "2.0", "id": "1", "method": method, "params": params });
    let mut child = Command::new(env!("CARGO_BIN_EXE_musubicad"))
        .arg("agent")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("run agent");
    // Dropping the handle closes stdin, which ends the session.
    writeln!(child.stdin.take().expect("stdin"), "{request}").expect("request");
    let output = child.wait_with_output().expect("agent output");
    let response: Value = serde_json::from_slice(&output.stdout).expect("json response");
    assert!(response["error"].is_null(), "{response}");
    response["result"].clone()
}

fn assert_base_warning(warnings: &Value) {
    let warnings = warnings.as_array().expect("warnings");
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert_eq!(warnings[0]["code"], "sketch_under_constrained");
    assert_eq!(warnings[0]["target_id"], "sketch:base");
}

#[test]
fn cli_prints_warnings_to_stderr_without_failing() {
    let dir = tempfile::tempdir().expect("tempdir");
    let document = loose_bracket(dir.path());
    let document = document.to_str().expect("path");
    let patch = dir.path().join("width.json");
    std::fs::write(
        &patch,
        json!({ "operations": [{ "type": "set_parameter", "id": "param:width", "expr": "90 mm" }] })
            .to_string(),
    )
    .expect("patch");
    let patch = patch.to_str().expect("path");

    for args in [
        &["validate", document][..],
        &["patch", document, patch, "--dry-run"],
        &["patch", document, patch],
    ] {
        let output = musubicad(args);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{args:?}: {stderr}");
        assert_eq!(
            stderr.matches("warning: sketch 'sketch:base'").count(),
            1,
            "{args:?}: {stderr}"
        );
        assert!(!String::from_utf8_lossy(&output.stdout).contains("warning"));
    }

    // The JSON report carries the warning itself, so stderr stays quiet.
    let output = musubicad(&["patch", document, patch, "--dry-run", "--json"]);
    assert!(output.stderr.is_empty());
    serde_json::from_slice::<Value>(&output.stdout).expect("json only");
}

#[test]
fn agents_get_warnings_from_validate_and_apply() {
    let dir = tempfile::tempdir().expect("tempdir");
    let document = loose_bracket(dir.path());
    let validated = call("opencad.validate", json!({ "path": document }));
    assert_eq!(validated["valid"], true);
    assert_base_warning(&validated["warnings"]);

    let width = |value: &str| json!({ "operations": [{ "type": "set_parameter", "id": "param:width", "expr": value }] });
    let applied = call(
        "opencad.patch_apply_document",
        json!({ "path": document, "patch": width("90 mm") }),
    );
    assert_base_warning(&applied["warnings"]);

    // Restoring the constraint clears the warning.
    let fixed = call(
        "opencad.patch_apply_document",
        json!({ "path": document, "patch": { "operations": [{
            "type": "add_sketch_constraint",
            "sketch_id": "sketch:base",
            "constraint": { "type": "vertical", "id": "con:e1_vertical", "line": "ent:e1" }
        }] } }),
    );
    assert_eq!(fixed["warnings"], json!([]));
    let validated = call("opencad.validate", json!({ "path": document }));
    assert_eq!(validated["warnings"], json!([]));
}
