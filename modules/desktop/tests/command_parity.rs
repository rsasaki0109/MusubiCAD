//! Static contract audit for Tauri/UI command parity.
//!
//! Tauri itself is intentionally excluded from the Rust workspace.  Including
//! the small command surfaces here keeps the audit headless and makes drift
//! fail in the normal workspace test rather than only during a GUI build.

const TAURI_SOURCE: &str = include_str!("../../../apps/desktop/src-tauri/src/lib.rs");
const UI_SOURCE: &str = include_str!("../../../apps/desktop/ui/main.js");
const HOLE_UI_SOURCE: &str = include_str!("../../../apps/desktop/ui/hole-controls.js");
const NEW_PART_UI_SOURCE: &str = include_str!("../../../apps/desktop/ui/new-part-controls.js");
const REVOLVE_UI_SOURCE: &str = include_str!("../../../apps/desktop/ui/revolve-controls.js");
const LIBRARY_UI_SOURCE: &str = include_str!("../../../apps/desktop/ui/library-controls.js");
const CLI_SOURCE: &str = include_str!("../../../modules/cli/src/commands.rs");
const CLI_PATCH_SOURCE: &str = include_str!("../../../modules/cli/src/patch.rs");
const AGENT_SOURCE: &str = include_str!("../../../modules/cli/src/agent.rs");
const DESKTOP_PARAMETERS_SOURCE: &str = include_str!("../../../modules/desktop/src/parameters.rs");
const DESKTOP_TEMPLATE_SOURCE: &str = include_str!("../../../modules/desktop/src/template.rs");
const DESKTOP_API_DOC: &str = include_str!("../../../docs/api/desktop.md");

#[test]
fn every_ui_model_command_has_a_tauri_handler_and_cli_or_agent_route() {
    // The first item is the exact command string passed to Tauri invoke; the
    // second is the corresponding Rust handler; the third documents the
    // command-line or Agent API route available outside the GUI.
    // `default_example_path` is a shell bootstrap helper: it only resolves a
    // repository-local path before a document is open and has no model command
    // equivalent. Refresh is intentionally only the existing inspect/preview
    // load path; regeneration/export stay reusable backend operations for the
    // headless smoke contract and are not Tauri/UI commands.
    let parity = [
        (
            "inspect_libraries_cmd",
            "inspect_libraries_cmd",
            "opencad.inspect_libraries",
        ),
        (
            "plan_library_insert_cmd",
            "plan_library_insert_cmd",
            "opencad.plan_library_insert",
        ),
        (
            "apply_library_insert_cmd",
            "apply_library_insert_cmd",
            "opencad.apply_library_insert",
        ),
        (
            "plan_library_override_cmd",
            "plan_library_override_cmd",
            "opencad.plan_library_override",
        ),
        (
            "apply_library_override_cmd",
            "apply_library_override_cmd",
            "opencad.apply_library_override",
        ),
        (
            "review_proposal_cmd",
            "review_proposal_cmd",
            "opencad.review_proposal",
        ),
        (
            "apply_proposal_cmd",
            "apply_proposal_cmd",
            "opencad.apply_proposal",
        ),
        (
            "plan_condition_edit_cmd",
            "plan_condition_edit_cmd",
            "opencad.plan_condition_edit",
        ),
        (
            "apply_condition_edit_cmd",
            "apply_condition_edit_cmd",
            "opencad.apply_condition_edit",
        ),
        (
            "list_document_versions_cmd",
            "list_document_versions_cmd",
            "opencad.list_document_versions",
        ),
        (
            "compare_document_version_cmd",
            "compare_document_version_cmd",
            "opencad.compare_document_version",
        ),
        (
            "inspect_creation_forms_cmd",
            "inspect_creation_forms_cmd",
            "opencad.inspect_creation_forms",
        ),
        (
            "plan_hole_create_cmd",
            "plan_hole_create_cmd",
            "opencad.plan_hole_create",
        ),
        (
            "apply_hole_create_cmd",
            "apply_hole_create_cmd",
            "opencad.apply_hole_create",
        ),
        (
            "plan_revolve_create_cmd",
            "plan_revolve_create_cmd",
            "opencad.plan_revolve_create",
        ),
        (
            "apply_revolve_create_cmd",
            "apply_revolve_create_cmd",
            "opencad.apply_revolve_create",
        ),
        (
            "plan_fillet_create_cmd",
            "plan_fillet_create_cmd",
            "opencad.plan_fillet_create",
        ),
        (
            "apply_fillet_create_cmd",
            "apply_fillet_create_cmd",
            "opencad.apply_fillet_create",
        ),
        (
            "plan_chamfer_create_cmd",
            "plan_chamfer_create_cmd",
            "opencad.plan_chamfer_create",
        ),
        (
            "apply_chamfer_create_cmd",
            "apply_chamfer_create_cmd",
            "opencad.apply_chamfer_create",
        ),
        (
            "inspect_sketch_creation_cmd",
            "inspect_sketch_creation_cmd",
            "opencad.inspect_sketch_creation",
        ),
        (
            "plan_sketch_create_cmd",
            "plan_sketch_create_cmd",
            "opencad.plan_sketch_create",
        ),
        (
            "apply_sketch_create_cmd",
            "apply_sketch_create_cmd",
            "opencad.apply_sketch_create",
        ),
        (
            "inspect_sketches_cmd",
            "inspect_sketches_cmd",
            "opencad.inspect_sketches",
        ),
        (
            "plan_sketch_edit_cmd",
            "plan_sketch_edit_cmd",
            "opencad.plan_sketch_edit",
        ),
        (
            "apply_sketch_edit_cmd",
            "apply_sketch_edit_cmd",
            "opencad.apply_sketch_edit",
        ),
        (
            "plan_selection_edit_cmd",
            "plan_selection_edit_cmd",
            "opencad.plan_selection_edit",
        ),
        (
            "apply_selection_edit_cmd",
            "apply_selection_edit_cmd",
            "opencad.apply_selection_edit",
        ),
        (
            "list_document_features_cmd",
            "list_document_features_cmd",
            "opencad.list_features",
        ),
        (
            "plan_feature_edit_cmd",
            "plan_feature_edit_cmd",
            "opencad.plan_feature_edit",
        ),
        (
            "apply_feature_edit_cmd",
            "apply_feature_edit_cmd",
            "opencad.apply_feature_edit",
        ),
        (
            "create_empty_part_cmd",
            "create_empty_part_cmd",
            "opencad.new_document",
        ),
        ("list_templates", "list_templates", "new"),
        ("inspect_document_cmd", "inspect_document_cmd", "inspect"),
        ("preview_document_cmd", "preview_document_cmd", "screenshot"),
        (
            "inspect_regeneration_cmd",
            "inspect_regeneration_cmd",
            "opencad.inspect_regeneration_document",
        ),
        (
            "inspect_parameter_intent_cmd",
            "inspect_parameter_intent_cmd",
            "intent",
        ),
        (
            "inspect_reference_intent_cmd",
            "inspect_reference_intent_cmd",
            "intent",
        ),
        (
            "create_template_document",
            "create_template_document",
            "new",
        ),
        (
            "list_document_parameters_cmd",
            "list_document_parameters_cmd",
            "params",
        ),
        (
            "list_document_warnings_cmd",
            "list_document_warnings_cmd",
            "opencad.validate",
        ),
        (
            "set_document_parameter_cmd",
            "set_document_parameter_cmd",
            "opencad.patch_apply_document",
        ),
        (
            "undo_document_cmd",
            "undo_document_cmd",
            "opencad.history_undo_document",
        ),
        (
            "redo_document_cmd",
            "redo_document_cmd",
            "opencad.history_redo_document",
        ),
        ("open_viewport_cmd", "open_viewport_cmd", "view"),
        (
            "pick_document_cmd",
            "pick_document_cmd",
            "opencad.pick_document",
        ),
    ];

    let registration = TAURI_SOURCE
        .split("tauri::generate_handler![")
        .nth(1)
        .and_then(|source| source.split("])").next())
        .expect("Tauri command registration must be present");

    for (ui_command, handler, parity_route) in parity {
        assert!(
            UI_SOURCE.contains(&format!("invoke(\"{ui_command}\""))
                || HOLE_UI_SOURCE.contains(&format!("invoke(\"{ui_command}\""))
                || NEW_PART_UI_SOURCE.contains(&format!("invoke(\"{ui_command}\""))
                || REVOLVE_UI_SOURCE.contains(&format!("invoke(\"{ui_command}\""))
                || LIBRARY_UI_SOURCE.contains(&format!("invoke(\"{ui_command}\"")),
            "UI command '{ui_command}' is not invoked by the product UI"
        );
        assert!(
            TAURI_SOURCE.contains(&format!("fn {handler}")),
            "UI command '{ui_command}' has no Tauri handler '{handler}'"
        );
        assert!(
            registration.contains(&format!("{handler},")),
            "Tauri handler '{handler}' is not registered in generate_handler"
        );
        assert!(
            CLI_SOURCE.contains(&format!("Some(\"{parity_route}\")"))
                || AGENT_SOURCE.contains(&format!("\"{parity_route}\"")),
            "UI command '{ui_command}' has no CLI/Agent parity route '{parity_route}'"
        );
    }

    assert!(
        !UI_SOURCE.contains("regenerate_document_cmd")
            && !TAURI_SOURCE.contains("regenerate_document_cmd")
            && !UI_SOURCE.contains("export_document_cmd")
            && !TAURI_SOURCE.contains("export_document_cmd"),
        "refresh must not expose removed regenerate/export Tauri commands"
    );
    assert!(
        !UI_SOURCE.contains("paramUndoStack")
            && !UI_SOURCE.contains("paramRedoStack")
            && !UI_SOURCE.contains("applyingParamHistory"),
        "UI must not maintain semantic inverse stacks; backend history is authoritative"
    );
    assert!(
        TAURI_SOURCE.contains("set_document_parameter_with_history(&path, &id, &expr, history)"),
        "Tauri parameter mutation must delegate to the shared desktop history helper"
    );
    assert!(
        DESKTOP_PARAMETERS_SOURCE.contains("DesignPatch::set_parameter(id, expr)")
            && DESKTOP_PARAMETERS_SOURCE.contains("apply_patch_with_history"),
        "desktop parameter edits must use the validated DesignPatch/history boundary"
    );
    assert!(
        CLI_PATCH_SOURCE.contains("apply_patch_to_document(&mut doc, &patch)")
            && AGENT_SOURCE.contains("apply_patch_with_history"),
        "CLI and Agent document patch routes must use the shared file transaction boundary"
    );
    assert!(
        DESKTOP_TEMPLATE_SOURCE.contains("pub fn create_document")
            && CLI_SOURCE.contains("new::create_document"),
        "desktop template creation and CLI new must share the template implementation"
    );
    assert!(
        DESKTOP_API_DOC.contains("Refresh") && DESKTOP_API_DOC.contains("run_desktop_smoke"),
        "desktop API documentation must describe the actual refresh and smoke contracts"
    );
}

#[test]
fn desktop_parameter_command_matches_direct_design_patch_transaction() {
    use opencad_ai::DesignPatch;
    use opencad_desktop::fixture::write_bracket_fixture_at;
    use opencad_desktop::{set_document_parameter_with_history, DocumentHistoryState};
    use opencad_file::{apply_patch_to_document, read_ocad};
    use tempfile::tempdir;

    let dir = tempdir().expect("tempdir");
    let path = dir.path().join("bracket.ocad.d");
    write_bracket_fixture_at(&path);
    let path_str = path.to_str().expect("path");
    let before = read_ocad(path_str).expect("before");
    let mut expected = before.clone();
    apply_patch_to_document(
        &mut expected,
        &DesignPatch::set_parameter("param:width", "100 mm"),
    )
    .expect("direct patch");

    let history: DocumentHistoryState =
        set_document_parameter_with_history(path_str, "param:width", "100 mm", None)
            .expect("desktop command");
    assert!(history.can_undo);
    assert_eq!(read_ocad(path_str).expect("after"), expected);
}

#[test]
fn ui_keeps_document_and_viewport_state_separate() {
    assert!(
        UI_SOURCE.contains("currentPath") && UI_SOURCE.contains("previewSync"),
        "UI must keep document path and viewport preview sync state explicit"
    );
    assert!(
        !UI_SOURCE.contains("currentPath.parameters")
            && !UI_SOURCE.contains("currentPath.feature_nodes"),
        "UI must not mutate the Design Graph directly"
    );
}

#[test]
fn library_panel_sends_intents_and_never_edits_source_or_pins() {
    // ADR-114 §5: the panel sends typed intents through plan/apply, keeps
    // review state disposable, and leaves re-pinning to the reviewed CLI
    // command; it never computes placements or writes source JSON.
    for forbidden in [
        "lib_pin",
        "pin_library",
        "write_ocad",
        "assemblies.json",
        "Math.cos",
        "Math.sin",
    ] {
        assert!(
            !LIBRARY_UI_SOURCE.contains(forbidden),
            "library panel must not use '{forbidden}'"
        );
    }
    assert!(LIBRARY_UI_SOURCE.contains("musubicad lib pin"));
    for (plan, apply) in [
        ("plan_library_insert_cmd", "apply_library_insert_cmd"),
        ("plan_library_override_cmd", "apply_library_override_cmd"),
    ] {
        let plan_at = LIBRARY_UI_SOURCE.find(plan).expect("plan");
        let apply_at = LIBRARY_UI_SOURCE.find(apply).expect("apply");
        assert!(plan_at < apply_at, "{plan} must precede {apply}");
    }
    assert!(UI_SOURCE.contains("invoke(\"inspect_libraries_cmd\""));
}
