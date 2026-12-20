//! MCAD-P18-008: `musubicad lib` list/show/search/verify/pin, with the
//! matching Agent API methods and MCP tools, on the `library_brackets`
//! example (OCCT).

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use opencad_assembly::library::{LIBRARY_MANIFEST_FILE, LIBRARY_TABLE_FILE};
use serde_json::{json, Value};

fn example() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/library_brackets.ocad.d")
}

fn lib(root: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_musubicad"))
        .arg("lib")
        .args(args)
        .args(["--project-root", root.to_str().expect("path")])
        .output()
        .expect("CLI")
}

fn lib_json(root: &Path, args: &[&str]) -> Value {
    let output = lib(root, args);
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

fn copy_example(dir: &Path) -> PathBuf {
    let root = dir.join("library_brackets.ocad.d");
    copy_dir(&example(), &root);
    root
}

fn rpc(mode: &str, message: Value) -> Value {
    let mut process = Command::new(env!("CARGO_BIN_EXE_musubicad"))
        .arg(mode)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("transport");
    writeln!(process.stdin.take().expect("stdin"), "{message}").expect("write");
    let output = process.wait_with_output().expect("wait");
    assert!(output.status.success());
    serde_json::from_slice(&output.stdout).expect("json")
}

fn agent(method: &str, params: Value) -> Value {
    rpc(
        "agent",
        json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}),
    )
}

#[test]
fn list_show_and_search_describe_the_example_library() {
    let root = example();
    let list = lib_json(&root, &["list"]);
    let library = &list["libraries"][0];
    assert_eq!(library["nickname"], "basic");
    assert_eq!(library["pin_ok"], true);
    assert_eq!(library["revision"], library["current_revision"]);
    assert_eq!(library["entries"], json!(["bracket"]));

    let show = lib_json(&root, &["show", "basic:bracket"]);
    assert_eq!(show["reference"], "basic:bracket");
    assert_eq!(show["entry"]["document"], "doc:bracket_001");
    assert_eq!(
        show["entry"]["exposed_parameters"][1],
        json!({"name": "thickness", "unit": "length", "min": "4 mm", "max": "12 mm"})
    );

    let hits = lib_json(&root, &["search", "MOUNTING", "hole"]);
    assert_eq!(hits["query"], "MOUNTING hole");
    assert_eq!(hits["matches"][0]["reference"], "basic:bracket");
    assert_eq!(
        hits["matches"][0]["exposed_parameters"],
        json!(["hole_diameter", "thickness"])
    );
    let none = lib_json(&root, &["search", "screw"]);
    assert_eq!(none["matches"], json!([]));

    for args in [
        &["show", "basic:nope"][..],
        &["show", "other:bracket"],
        &["show", "bad"],
    ] {
        assert!(!lib(&root, args).status.success(), "{args:?}");
    }
}

#[test]
fn verify_regenerates_defaults_allowed_values_and_range_bounds() {
    let report = lib_json(&example(), &["verify"]);
    assert_eq!(report["passed"], true);
    let cases = report["libraries"][0]["entries"][0]["cases"]
        .as_array()
        .expect("cases");
    let volume = |overrides: Value| {
        cases
            .iter()
            .find(|case| {
                case.get("parameter_overrides")
                    .cloned()
                    .unwrap_or(json!(null))
                    == overrides
            })
            .and_then(|case| case["volume_m3"].as_f64())
            .expect("case volume")
    };
    assert_eq!(
        cases.len(),
        5,
        "defaults, two allowed holes, two thickness bounds"
    );
    let default = volume(json!(null));
    let thin = volume(json!({"thickness": "4 mm"}));
    let thick = volume(json!({"thickness": "12 mm"}));
    // The bracket is a prism through its thickness: volume scales linearly
    // from the 6 mm default.
    assert!((thick / thin - 3.).abs() < 1e-9, "{thick} / {thin}");
    assert!((default / thin - 1.5).abs() < 1e-9, "{default} / {thin}");
    assert!(volume(json!({"hole_diameter": "8 mm"})) > volume(json!({"hole_diameter": "10 mm"})));
}

#[test]
fn a_reviewed_library_change_is_reported_then_repinned() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = copy_example(dir.path());
    let manifest = root.join("libs/basic").join(LIBRARY_MANIFEST_FILE);
    let text = fs::read_to_string(&manifest).expect("manifest");
    fs::write(
        &manifest,
        text.replace("Example parts library", "Example parts library, reviewed"),
    )
    .expect("edit");
    let table = root.join(LIBRARY_TABLE_FILE);
    let before = fs::read_to_string(&table).expect("table");

    let list = lib_json(&root, &["list"]);
    assert_eq!(list["libraries"][0]["pin_ok"], false);
    let stale = lib(&root, &["verify"]);
    assert!(!stale.status.success());
    let report: Value = serde_json::from_slice(&stale.stdout).expect("json");
    assert_eq!(report["passed"], false);
    assert!(report["libraries"][0]["error"]
        .as_str()
        .is_some_and(|e| e.contains("musubicad lib pin basic")));
    assert_eq!(
        fs::read_to_string(&table).expect("table"),
        before,
        "read-only"
    );

    let pin = lib_json(&root, &["pin", "basic"]);
    assert_eq!(pin["changed"], true);
    assert_eq!(pin["revision"], list["libraries"][0]["current_revision"]);
    let after = fs::read_to_string(&table).expect("table");
    assert_eq!(
        after,
        before.replace(
            pin["previous"].as_str().expect("previous"),
            pin["revision"].as_str().expect("revision")
        ),
        "only the revision changes"
    );
    assert_eq!(lib_json(&root, &["verify"])["passed"], true);
    assert_eq!(lib_json(&root, &["pin", "basic"])["changed"], false);
}

#[test]
fn pin_refuses_entry_files_that_do_not_match_their_checksums() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = copy_example(dir.path());
    let features = root.join("libs/basic/bracket.ocad.d/graph/features.json");
    let text = fs::read_to_string(&features).expect("features");
    fs::write(&features, text.replace("0.", "1.")).expect("tamper");
    let table = root.join(LIBRARY_TABLE_FILE);
    let before = fs::read_to_string(&table).expect("table");

    let verify = lib(&root, &["verify", "basic"]);
    assert!(!verify.status.success());
    let report: Value = serde_json::from_slice(&verify.stdout).expect("json");
    let entry = &report["libraries"][0]["entries"][0];
    assert_eq!(entry["passed"], false);
    assert!(
        entry["error"]
            .as_str()
            .is_some_and(|e| e.contains("checksum")),
        "{entry}"
    );

    let pin = lib(&root, &["pin", "basic"]);
    assert!(!pin.status.success());
    assert!(String::from_utf8_lossy(&pin.stderr).contains("cannot pin library 'basic'"));
    assert_eq!(fs::read_to_string(&table).expect("table"), before);
    assert!(!lib(&root, &["pin", "missing"]).status.success());
    assert!(!lib(&root, &["verify", "missing"]).status.success());
}

#[test]
fn agent_and_mcp_carry_the_same_arguments() {
    let root = example();
    let root_text = root.to_str().expect("path");
    let cli = lib_json(&root, &["show", "basic:bracket"]);
    let shown = agent(
        "opencad.lib_show",
        json!({"project_root": root_text, "reference": "basic:bracket"}),
    );
    assert_eq!(shown["result"], cli);
    let listed = agent("opencad.lib_list", json!({"project_root": root_text}));
    assert_eq!(listed["result"], lib_json(&root, &["list"]));

    for params in [
        json!({"project_root": root_text}),
        json!({"project_root": root_text, "reference": "basic:bracket", "query": "x"}),
        json!({"project_root": root_text, "reference": "basic:bracket", "extra": 1}),
    ] {
        let refused = agent("opencad.lib_show", params.clone());
        assert_eq!(refused["error"]["code"], -32602, "{params} -> {refused}");
    }

    let mcp = rpc(
        "mcp",
        json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {
            "name": "lib_search",
            "arguments": {"project_root": root_text, "query": "bracket"}
        }}),
    );
    let text = mcp["result"]["content"][0]["text"].as_str().expect("text");
    let found: Value = serde_json::from_str(text).expect("json");
    assert_eq!(found, lib_json(&root, &["search", "bracket"]));
}

#[test]
fn inspect_libraries_reads_the_panel_state_through_agent_and_mcp() {
    let root = example();
    let path = root.to_str().expect("path");
    let panel = agent("opencad.inspect_libraries", json!({"path": path}));
    let result = &panel["result"];
    assert_eq!(result["libraries"], lib_json(&root, &["list"])["libraries"]);
    assert_eq!(result["entries"][0]["reference"], "basic:bracket");
    assert_eq!(result["components"][0]["reference"], "basic:bracket");
    assert_eq!(
        result["components"][0]["instances"][1]["parameter_overrides"],
        json!({"thickness": "12 mm"})
    );

    let mcp = rpc(
        "mcp",
        json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {
            "name": "inspect_libraries",
            "arguments": {"path": path}
        }}),
    );
    let text = mcp["result"]["content"][0]["text"].as_str().expect("text");
    let via_mcp: Value = serde_json::from_str(text).expect("json");
    assert_eq!(&via_mcp, result);

    let part = root.join("../bracket.ocad.d");
    let refused = agent(
        "opencad.inspect_libraries",
        json!({"path": part.to_str().expect("path")}),
    );
    assert!(refused["error"]["message"]
        .as_str()
        .is_some_and(|message| message.contains("not an assembly")));
}

#[test]
fn library_insert_plans_through_mcp_and_applies_through_agent() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = copy_example(dir.path());
    let path = root.to_str().expect("path");
    let revision = agent("opencad.inspect_libraries", json!({"path": path}))["result"]["revision"]
        .as_str()
        .expect("revision")
        .to_string();
    let insert = json!({
        "revision": revision,
        "reference": "basic:bracket",
        "name": "Third Bracket",
        "translation": ["0 mm", "60 mm", "0 mm"],
        "rotation": ["0 deg", "0 deg", "90 deg"],
        "parameter_overrides": {"thickness": "12 mm"}
    });
    let before = fs::read(root.join("graph/assemblies.json")).expect("read");

    let mcp = rpc(
        "mcp",
        json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {
            "name": "plan_library_insert",
            "arguments": {"path": path, "insert": insert}
        }}),
    );
    assert_eq!(mcp["result"]["isError"], false, "{mcp}");
    let text = mcp["result"]["content"][0]["text"].as_str().expect("text");
    let plan: Value = serde_json::from_str(text).expect("json");
    assert_eq!(plan["component_id"], "component:bracket");
    assert_eq!(plan["reuses_component"], true);
    assert_eq!(plan["bom_line"]["quantity_before"], 1);
    assert_eq!(plan["bom_line"]["quantity_after"], 2);
    assert_eq!(
        fs::read(root.join("graph/assemblies.json")).expect("read"),
        before
    );

    let refused = agent(
        "opencad.plan_library_insert",
        json!({"path": path, "insert": insert, "history": {}}),
    );
    assert_eq!(refused["error"]["code"], -32602, "{refused}");

    let applied = agent(
        "opencad.apply_library_insert",
        json!({"path": path, "insert": insert}),
    );
    let result = &applied["result"];
    assert_eq!(
        result["plan"]["instance_id"], plan["instance_id"],
        "{applied}"
    );
    assert_eq!(result["history"]["can_undo"], true);
    let after = agent("opencad.inspect_libraries", json!({"path": path}));
    assert_eq!(after["result"]["revision"], result["revision"]);
    assert_eq!(
        after["result"]["components"][0]["instances"]
            .as_array()
            .expect("instances")
            .len(),
        3
    );

    let stale = agent(
        "opencad.apply_library_insert",
        json!({"path": path, "insert": insert}),
    );
    assert!(stale["error"]["message"]
        .as_str()
        .is_some_and(|m| m.contains("changed since it was inspected")));
}

#[test]
fn library_override_plans_through_mcp_and_applies_through_agent() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = copy_example(dir.path());
    let path = root.to_str().expect("path");
    let revision = agent("opencad.inspect_libraries", json!({"path": path}))["result"]["revision"]
        .as_str()
        .expect("revision")
        .to_string();
    // The left bracket uses the defaults; 8 mm thickness moves it to a new line.
    let edit = json!({
        "revision": revision,
        "instance": "instance:left",
        "name": "thickness",
        "value": "8 mm"
    });
    let before = fs::read(root.join("graph/assemblies.json")).expect("read");

    let mcp = rpc(
        "mcp",
        json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {
            "name": "plan_library_override",
            "arguments": {"path": path, "edit": edit}
        }}),
    );
    assert_eq!(mcp["result"]["isError"], false, "{mcp}");
    let text = mcp["result"]["content"][0]["text"].as_str().expect("text");
    let plan: Value = serde_json::from_str(text).expect("json");
    assert_eq!(plan["no_op"], false);
    assert_eq!(plan["bom_line_before"]["quantity_after"], 0);
    assert_eq!(plan["bom_line_after"]["quantity_before"], 0);
    assert_eq!(plan["bom_line_after"]["quantity_after"], 1);
    assert_ne!(plan["after"]["volume_m3"], plan["before"]["volume_m3"]);
    assert_eq!(
        fs::read(root.join("graph/assemblies.json")).expect("read"),
        before
    );

    let refused = agent(
        "opencad.plan_library_override",
        json!({"path": path, "edit": edit, "history": {}}),
    );
    assert_eq!(refused["error"]["code"], -32602, "{refused}");

    let applied = agent(
        "opencad.apply_library_override",
        json!({"path": path, "edit": edit}),
    );
    assert_eq!(applied["result"]["history"]["can_undo"], true, "{applied}");
    let after = agent("opencad.inspect_libraries", json!({"path": path}));
    assert_eq!(after["result"]["revision"], applied["result"]["revision"]);
    assert_eq!(
        after["result"]["components"][0]["instances"][0]["parameter_overrides"],
        json!({"thickness": "8 mm"})
    );
}
