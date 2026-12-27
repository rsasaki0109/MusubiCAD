use std::path::{Path, PathBuf};

use opencad_desktop::{
    create_document, inspect_document, inspect_document_regeneration, inspect_parameter_intent,
    inspect_reference_intent, list_document_parameters, load_view_data, pick_document,
    preview_document, redo_document_with_history, run_desktop_smoke,
    run_document_viewport_with_sync, set_document_parameter_with_history,
    undo_document_with_history, DocumentHistory, DocumentHistoryState, DocumentInspect,
    DocumentPreview, DocumentTemplate, ParameterIntent, ParameterRow, PickOptions, PickSummary,
    PreviewSynced, ReferenceIntent, RegenInspectionResult, PREVIEW_HEIGHT, PREVIEW_WIDTH,
};
use serde::Serialize;
use tauri::{AppHandle, Emitter};

#[derive(Debug, Clone, Serialize)]
struct TemplateInfo {
    id: String,
    label: String,
}

fn map_error(err: opencad_core::OpenCadError) -> String {
    err.to_string()
}

/// Part library panel state of an assembly (ADR-114, MCAD-P19-002).
#[tauri::command]
fn inspect_libraries_cmd(
    path: String,
) -> Result<opencad_desktop::libraries::LibraryPanelInspect, String> {
    opencad_desktop::libraries::inspect_libraries(std::path::Path::new(&path)).map_err(map_error)
}

/// Review a library part insert (ADR-114 §3, MCAD-P19-003).
#[tauri::command]
fn plan_library_insert_cmd(
    path: String,
    insert: opencad_desktop::library_insert::LibraryInsert,
) -> Result<opencad_desktop::library_insert::LibraryInsertPlan, String> {
    opencad_desktop::library_insert::plan_document_library_insert(
        std::path::Path::new(&path),
        &insert,
    )
    .map_err(map_error)
}

#[tauri::command]
fn apply_library_insert_cmd(
    path: String,
    insert: opencad_desktop::library_insert::LibraryInsert,
    history: Option<DocumentHistory>,
) -> Result<opencad_desktop::library_insert::LibraryInsertResult, String> {
    opencad_desktop::library_insert::apply_document_library_insert(
        std::path::Path::new(&path),
        &insert,
        history,
    )
    .map_err(map_error)
}

/// Review a library override edit (ADR-114 §4, MCAD-P19-004).
#[tauri::command]
fn plan_library_override_cmd(
    path: String,
    edit: opencad_desktop::library_override::LibraryOverride,
) -> Result<opencad_desktop::library_override::LibraryOverridePlan, String> {
    opencad_desktop::library_override::plan_document_library_override(
        std::path::Path::new(&path),
        &edit,
    )
    .map_err(map_error)
}

#[tauri::command]
fn apply_library_override_cmd(
    path: String,
    edit: opencad_desktop::library_override::LibraryOverride,
    history: Option<DocumentHistory>,
) -> Result<opencad_desktop::library_override::LibraryOverrideResult, String> {
    opencad_desktop::library_override::apply_document_library_override(
        std::path::Path::new(&path),
        &edit,
        history,
    )
    .map_err(map_error)
}

#[tauri::command]
fn review_proposal_cmd(
    path: String,
    request: opencad_desktop::proposal::ProposalRequest,
) -> Result<opencad_desktop::proposal::ProposalReview, String> {
    opencad_desktop::proposal::review_document_proposal(&path, &request).map_err(map_error)
}

#[tauri::command]
fn apply_proposal_cmd(
    path: String,
    request: opencad_desktop::proposal::ProposalApply,
    history: Option<DocumentHistory>,
) -> Result<opencad_desktop::FeatureEditResult, String> {
    opencad_desktop::proposal::apply_document_proposal(&path, &request, history).map_err(map_error)
}

#[tauri::command]
fn plan_condition_edit_cmd(
    path: String,
    request: opencad_desktop::conditions::ConditionRequest,
) -> Result<opencad_desktop::conditions::ConditionPlan, String> {
    opencad_desktop::conditions::plan_document_condition_edit(&path, &request).map_err(map_error)
}

#[tauri::command]
fn apply_condition_edit_cmd(
    path: String,
    request: opencad_desktop::conditions::ConditionRequest,
    history: Option<DocumentHistory>,
) -> Result<opencad_desktop::FeatureEditResult, String> {
    opencad_desktop::conditions::apply_document_condition_edit(&path, &request, history)
        .map_err(map_error)
}

#[tauri::command]
fn list_document_versions_cmd(
    path: String,
) -> Result<opencad_desktop::git_versions::DocumentVersions, String> {
    opencad_desktop::git_versions::list_document_versions(&path).map_err(map_error)
}

#[tauri::command]
fn compare_document_version_cmd(
    path: String,
    revision: String,
) -> Result<opencad_desktop::version_compare::VersionComparison, String> {
    opencad_desktop::version_compare::compare_document_version(&path, &revision).map_err(map_error)
}

#[tauri::command]
fn inspect_creation_forms_cmd(
    path: String,
) -> Result<opencad_desktop::creation_forms::CreationForms, String> {
    opencad_desktop::creation_forms::inspect_document_creation_forms(&path).map_err(map_error)
}

#[tauri::command]
fn inspect_hole_creation_cmd(
    path: String,
) -> Result<opencad_desktop::hole_creation::HoleCreationState, String> {
    opencad_desktop::hole_creation::inspect_document_hole_creation(&path).map_err(map_error)
}
#[tauri::command]
fn plan_hole_create_cmd(
    path: String,
    create: opencad_desktop::hole_creation::HoleCreate,
) -> Result<opencad_desktop::hole_creation::HoleCreatePlan, String> {
    opencad_desktop::hole_creation::plan_document_hole_create(&path, &create).map_err(map_error)
}
#[tauri::command]
fn apply_hole_create_cmd(
    path: String,
    create: opencad_desktop::hole_creation::HoleCreate,
    history: Option<DocumentHistory>,
) -> Result<opencad_desktop::FeatureEditResult, String> {
    opencad_desktop::hole_creation::apply_document_hole_create(&path, &create, history)
        .map_err(map_error)
}

#[tauri::command]
fn inspect_revolve_creation_cmd(
    path: String,
) -> Result<opencad_desktop::revolve_creation::RevolveCreationState, String> {
    opencad_desktop::revolve_creation::inspect_document_revolve_creation(&path).map_err(map_error)
}
#[tauri::command]
fn plan_revolve_create_cmd(
    path: String,
    create: opencad_desktop::revolve_creation::RevolveCreate,
) -> Result<opencad_desktop::revolve_creation::RevolveCreatePlan, String> {
    opencad_desktop::revolve_creation::plan_document_revolve_create(&path, &create)
        .map_err(map_error)
}
#[tauri::command]
fn apply_revolve_create_cmd(
    path: String,
    create: opencad_desktop::revolve_creation::RevolveCreate,
    history: Option<DocumentHistory>,
) -> Result<opencad_desktop::FeatureEditResult, String> {
    opencad_desktop::revolve_creation::apply_document_revolve_create(&path, &create, history)
        .map_err(map_error)
}

#[tauri::command]
fn inspect_fillet_creation_cmd(
    path: String,
) -> Result<opencad_desktop::fillet_creation::FilletCreationState, String> {
    opencad_desktop::fillet_creation::inspect_document_fillet_creation(&path).map_err(map_error)
}
#[tauri::command]
fn plan_fillet_create_cmd(
    path: String,
    create: opencad_desktop::fillet_creation::FilletCreate,
) -> Result<opencad_desktop::fillet_creation::FilletCreatePlan, String> {
    opencad_desktop::fillet_creation::plan_document_fillet_create(&path, &create).map_err(map_error)
}
#[tauri::command]
fn apply_fillet_create_cmd(
    path: String,
    create: opencad_desktop::fillet_creation::FilletCreate,
    history: Option<DocumentHistory>,
) -> Result<opencad_desktop::FeatureEditResult, String> {
    opencad_desktop::fillet_creation::apply_document_fillet_create(&path, &create, history)
        .map_err(map_error)
}

#[tauri::command]
fn inspect_chamfer_creation_cmd(
    path: String,
) -> Result<opencad_desktop::chamfer_creation::ChamferCreationState, String> {
    opencad_desktop::chamfer_creation::inspect_document_chamfer_creation(&path).map_err(map_error)
}
#[tauri::command]
fn plan_chamfer_create_cmd(
    path: String,
    create: opencad_desktop::chamfer_creation::ChamferCreate,
) -> Result<opencad_desktop::chamfer_creation::ChamferCreatePlan, String> {
    opencad_desktop::chamfer_creation::plan_document_chamfer_create(&path, &create)
        .map_err(map_error)
}
#[tauri::command]
fn apply_chamfer_create_cmd(
    path: String,
    create: opencad_desktop::chamfer_creation::ChamferCreate,
    history: Option<DocumentHistory>,
) -> Result<opencad_desktop::FeatureEditResult, String> {
    opencad_desktop::chamfer_creation::apply_document_chamfer_create(&path, &create, history)
        .map_err(map_error)
}

#[tauri::command]
fn inspect_shell_creation_cmd(
    path: String,
) -> Result<opencad_desktop::shell_creation::ShellCreationState, String> {
    opencad_desktop::shell_creation::inspect_document_shell_creation(&path).map_err(map_error)
}
#[tauri::command]
fn plan_shell_create_cmd(
    path: String,
    create: opencad_desktop::shell_creation::ShellCreate,
) -> Result<opencad_desktop::shell_creation::ShellCreatePlan, String> {
    opencad_desktop::shell_creation::plan_document_shell_create(&path, &create).map_err(map_error)
}
#[tauri::command]
fn apply_shell_create_cmd(
    path: String,
    create: opencad_desktop::shell_creation::ShellCreate,
    history: Option<DocumentHistory>,
) -> Result<opencad_desktop::FeatureEditResult, String> {
    opencad_desktop::shell_creation::apply_document_shell_create(&path, &create, history)
        .map_err(map_error)
}

#[tauri::command]
fn inspect_pattern_creation_cmd(
    path: String,
) -> Result<opencad_desktop::pattern_creation::PatternCreationState, String> {
    opencad_desktop::pattern_creation::inspect_document_pattern_creation(&path).map_err(map_error)
}
#[tauri::command]
fn plan_pattern_create_cmd(
    path: String,
    create: opencad_desktop::pattern_creation::PatternCreate,
) -> Result<opencad_desktop::pattern_creation::PatternCreatePlan, String> {
    opencad_desktop::pattern_creation::plan_document_pattern_create(&path, &create)
        .map_err(map_error)
}
#[tauri::command]
fn apply_pattern_create_cmd(
    path: String,
    create: opencad_desktop::pattern_creation::PatternCreate,
    history: Option<DocumentHistory>,
) -> Result<opencad_desktop::FeatureEditResult, String> {
    opencad_desktop::pattern_creation::apply_document_pattern_create(&path, &create, history)
        .map_err(map_error)
}

#[tauri::command]
fn inspect_loft_creation_cmd(
    path: String,
) -> Result<opencad_desktop::loft_creation::LoftCreationState, String> {
    opencad_desktop::loft_creation::inspect_document_loft_creation(&path).map_err(map_error)
}
#[tauri::command]
fn plan_loft_create_cmd(
    path: String,
    create: opencad_desktop::loft_creation::LoftCreate,
) -> Result<opencad_desktop::loft_creation::LoftCreatePlan, String> {
    opencad_desktop::loft_creation::plan_document_loft_create(&path, &create).map_err(map_error)
}
#[tauri::command]
fn apply_loft_create_cmd(
    path: String,
    create: opencad_desktop::loft_creation::LoftCreate,
    history: Option<DocumentHistory>,
) -> Result<opencad_desktop::FeatureEditResult, String> {
    opencad_desktop::loft_creation::apply_document_loft_create(&path, &create, history)
        .map_err(map_error)
}

#[tauri::command]
fn inspect_sweep_creation_cmd(
    path: String,
) -> Result<opencad_desktop::sweep_creation::SweepCreationState, String> {
    opencad_desktop::sweep_creation::inspect_document_sweep_creation(&path).map_err(map_error)
}
#[tauri::command]
fn plan_sweep_create_cmd(
    path: String,
    create: opencad_desktop::sweep_creation::SweepCreate,
) -> Result<opencad_desktop::sweep_creation::SweepCreatePlan, String> {
    opencad_desktop::sweep_creation::plan_document_sweep_create(&path, &create).map_err(map_error)
}
#[tauri::command]
fn apply_sweep_create_cmd(
    path: String,
    create: opencad_desktop::sweep_creation::SweepCreate,
    history: Option<DocumentHistory>,
) -> Result<opencad_desktop::FeatureEditResult, String> {
    opencad_desktop::sweep_creation::apply_document_sweep_create(&path, &create, history)
        .map_err(map_error)
}

#[tauri::command]
fn inspect_plane_creation_cmd(
    path: String,
) -> Result<opencad_desktop::plane_creation::PlaneCreationState, String> {
    opencad_desktop::plane_creation::inspect_document_plane_creation(&path).map_err(map_error)
}
#[tauri::command]
fn plan_plane_create_cmd(
    path: String,
    create: opencad_desktop::plane_creation::PlaneCreate,
) -> Result<opencad_desktop::plane_creation::PlaneCreatePlan, String> {
    opencad_desktop::plane_creation::plan_document_plane_create(&path, &create).map_err(map_error)
}
#[tauri::command]
fn apply_plane_create_cmd(
    path: String,
    create: opencad_desktop::plane_creation::PlaneCreate,
    history: Option<DocumentHistory>,
) -> Result<opencad_desktop::FeatureEditResult, String> {
    opencad_desktop::plane_creation::apply_document_plane_create(&path, &create, history)
        .map_err(map_error)
}

#[tauri::command]
fn plan_sketch_offset_cmd(
    path: String,
    offset: opencad_desktop::sketch_offset::SketchOffset,
) -> Result<opencad_desktop::sketch_offset::SketchOffsetPlan, String> {
    opencad_desktop::sketch_offset::plan_document_sketch_offset(&path, &offset).map_err(map_error)
}
#[tauri::command]
fn apply_sketch_offset_cmd(
    path: String,
    offset: opencad_desktop::sketch_offset::SketchOffset,
    history: Option<DocumentHistory>,
) -> Result<opencad_desktop::FeatureEditResult, String> {
    opencad_desktop::sketch_offset::apply_document_sketch_offset(&path, &offset, history)
        .map_err(map_error)
}

#[tauri::command]
fn inspect_sketch_creation_cmd(
    path: String,
) -> Result<opencad_desktop::sketch_creation::SketchCreationState, String> {
    opencad_desktop::sketch_creation::inspect_document_sketch_creation(&path).map_err(map_error)
}
#[tauri::command]
fn plan_sketch_create_cmd(
    path: String,
    create: opencad_desktop::sketch_creation::SketchCreate,
) -> Result<opencad_desktop::sketch_creation::SketchCreatePlan, String> {
    opencad_desktop::sketch_creation::plan_document_sketch_create(&path, &create).map_err(map_error)
}
#[tauri::command]
fn apply_sketch_create_cmd(
    path: String,
    create: opencad_desktop::sketch_creation::SketchCreate,
    history: Option<DocumentHistory>,
) -> Result<opencad_desktop::FeatureEditResult, String> {
    opencad_desktop::sketch_creation::apply_document_sketch_create(&path, &create, history)
        .map_err(map_error)
}

#[tauri::command]
fn inspect_sketches_cmd(
    path: String,
) -> Result<opencad_desktop::sketch_editor::SketchEditorState, String> {
    opencad_desktop::sketch_editor::inspect_document_sketches(&path).map_err(map_error)
}
#[tauri::command]
fn plan_sketch_edit_cmd(
    path: String,
    edit: opencad_desktop::sketch_editor::SketchEdit,
) -> Result<opencad_desktop::sketch_editor::SketchEditPlan, String> {
    opencad_desktop::sketch_editor::plan_document_sketch_edit(&path, &edit).map_err(map_error)
}
#[tauri::command]
fn inspect_sketch_curve_edit_cmd(
    path: String,
    query: opencad_desktop::sketch_editor::SketchCurveEditQuery,
) -> Result<opencad_desktop::sketch_editor::SketchCurveEditOptions, String> {
    opencad_desktop::sketch_editor::inspect_document_curve_edit(&path, &query).map_err(map_error)
}
#[tauri::command]
fn apply_sketch_edit_cmd(
    path: String,
    edit: opencad_desktop::sketch_editor::SketchEdit,
    history: Option<DocumentHistory>,
) -> Result<opencad_desktop::FeatureEditResult, String> {
    opencad_desktop::sketch_editor::apply_document_sketch_edit(&path, &edit, history)
        .map_err(map_error)
}

#[tauri::command]
fn plan_selection_edit_cmd(
    path: String,
    edit: opencad_desktop::selection::SelectionEdit,
) -> Result<opencad_desktop::FeatureEditPlan, String> {
    opencad_desktop::selection::plan_document_selection_edit(&path, &edit).map_err(map_error)
}

#[tauri::command]
fn apply_selection_edit_cmd(
    path: String,
    edit: opencad_desktop::selection::SelectionEdit,
    history: Option<DocumentHistory>,
) -> Result<opencad_desktop::FeatureEditResult, String> {
    opencad_desktop::selection::apply_document_selection_edit(&path, &edit, history)
        .map_err(map_error)
}

#[tauri::command]
fn list_document_features_cmd(path: String) -> Result<opencad_desktop::FeatureTree, String> {
    opencad_desktop::list_document_features(&path).map_err(map_error)
}

#[tauri::command]
fn plan_feature_edit_cmd(
    path: String,
    revision: String,
    edit: opencad_desktop::FeatureEdit,
) -> Result<opencad_desktop::FeatureEditPlan, String> {
    opencad_desktop::plan_document_feature_edit(&path, &revision, edit).map_err(map_error)
}

#[tauri::command]
fn apply_feature_edit_cmd(
    path: String,
    revision: String,
    edit: opencad_desktop::FeatureEdit,
    history: Option<DocumentHistory>,
) -> Result<opencad_desktop::FeatureEditResult, String> {
    opencad_desktop::apply_document_feature_edit(&path, &revision, edit, history).map_err(map_error)
}

#[tauri::command]
fn list_templates() -> Vec<TemplateInfo> {
    DocumentTemplate::all()
        .iter()
        .map(|template| TemplateInfo {
            id: template.as_str().to_string(),
            label: template.as_str().replace('-', " "),
        })
        .collect()
}

#[tauri::command]
fn default_example_path() -> Option<String> {
    let cwd = std::env::current_dir().ok()?;
    let mut candidates = vec![
        cwd.join("examples/bracket.ocad.d"),
        cwd.join("../../examples/bracket.ocad.d"),
    ];
    if let Ok(manifest) = std::env::var("CARGO_MANIFEST_DIR") {
        let manifest_dir = PathBuf::from(manifest);
        if let Some(workspace) = manifest_dir.parent().and_then(|p| p.parent()) {
            candidates.push(workspace.join("examples/bracket.ocad.d"));
        }
    }
    candidates
        .into_iter()
        .find(|path| path.is_dir())
        .map(|path| path.to_string_lossy().to_string())
}

#[tauri::command]
fn inspect_document_cmd(path: String) -> Result<DocumentInspect, String> {
    inspect_document(&path).map_err(map_error)
}

#[tauri::command]
fn preview_document_cmd(path: String) -> Result<DocumentPreview, String> {
    preview_document(&path).map_err(map_error)
}

#[tauri::command]
fn inspect_regeneration_cmd(path: String) -> Result<RegenInspectionResult, String> {
    inspect_document_regeneration(&path).map_err(map_error)
}

#[tauri::command]
fn inspect_parameter_intent_cmd(path: String, id: String) -> Result<ParameterIntent, String> {
    inspect_parameter_intent(&path, &id).map_err(map_error)
}

#[tauri::command]
fn inspect_reference_intent_cmd(
    path: String,
    reference: String,
) -> Result<ReferenceIntent, String> {
    inspect_reference_intent(&path, &reference).map_err(map_error)
}

/// Create an empty part; the backend completes the extension and refuses to overwrite.
#[tauri::command]
fn create_empty_part_cmd(
    path: String,
    name: String,
) -> Result<opencad_desktop::new_document::CreatedDocument, String> {
    opencad_desktop::new_document::create_empty_part(&path, &name).map_err(map_error)
}

#[tauri::command]
fn create_template_document(path: String, template_id: String) -> Result<(), String> {
    let template = DocumentTemplate::parse(&template_id).map_err(map_error)?;
    if Path::new(&path).exists() {
        return Err(format!("path already exists: {path}"));
    }
    create_document(&path, template).map_err(map_error)
}

#[tauri::command]
fn list_document_parameters_cmd(path: String) -> Result<Vec<ParameterRow>, String> {
    list_document_parameters(&path).map_err(map_error)
}

/// Sketches that a parameter edit can move or skew (MCAD-P15-016).
#[tauri::command]
fn list_document_warnings_cmd(
    path: String,
) -> Result<Vec<opencad_core::ValidationMessage>, String> {
    opencad_desktop::list_document_warnings(&path).map_err(map_error)
}

#[tauri::command]
fn set_document_parameter_cmd(
    path: String,
    id: String,
    expr: String,
    history: Option<DocumentHistory>,
) -> Result<DocumentHistoryState, String> {
    set_document_parameter_with_history(&path, &id, &expr, history).map_err(map_error)
}

#[tauri::command]
fn undo_document_cmd(
    path: String,
    history: DocumentHistory,
) -> Result<DocumentHistoryState, String> {
    undo_document_with_history(&path, history).map_err(map_error)
}

#[tauri::command]
fn redo_document_cmd(
    path: String,
    history: DocumentHistory,
) -> Result<DocumentHistoryState, String> {
    redo_document_with_history(&path, history).map_err(map_error)
}

#[tauri::command]
fn open_viewport_cmd(app: AppHandle, path: String) -> Result<(), String> {
    let data = load_view_data(&path).map_err(map_error)?;
    let title = data.name.clone();
    let app_handle = app.clone();
    let app_syncing = app.clone();
    let app_synced = app.clone();
    let app_aborted = app.clone();
    std::thread::spawn(move || {
        let on_pick = move |summary: PickSummary| {
            if let Err(err) = app_handle.emit("viewport-pick", &summary) {
                eprintln!("failed to emit viewport pick: {err}");
            }
        };
        let on_camera_sync = (
            move || {
                if let Err(err) = app_syncing.emit("preview-syncing", ()) {
                    eprintln!("failed to emit preview syncing: {err}");
                }
            },
            move |synced: PreviewSynced| {
                if let Err(err) = app_synced.emit("preview-synced", &synced) {
                    eprintln!("failed to emit preview sync: {err}");
                }
            },
            move || {
                if let Err(err) = app_aborted.emit("preview-sync-failed", ()) {
                    eprintln!("failed to emit preview sync failed: {err}");
                }
            },
        );
        if let Err(err) =
            run_document_viewport_with_sync(data, &title, Some(on_pick), Some(on_camera_sync))
        {
            eprintln!("viewport error: {err}");
        }
    });
    Ok(())
}

#[tauri::command]
fn pick_document_cmd(path: String, x: f64, y: f64) -> Result<PickSummary, String> {
    let options = PickOptions {
        x,
        y,
        width: PREVIEW_WIDTH,
        height: PREVIEW_HEIGHT,
    };
    pick_document(&path, &options).map_err(map_error)
}

/// Handle the non-GUI command-line modes used by release checks.
///
/// `None` means that the arguments are not a headless mode and the caller
/// should continue into the Tauri event loop.  Returning an exit code keeps
/// this parser testable without starting a native window in CI.
pub fn run_headless(args: &[String]) -> Option<i32> {
    match args {
        [flag] if flag == "--version" || flag == "-V" => {
            println!("musubicad-desktop {}", env!("CARGO_PKG_VERSION"));
            Some(0)
        }
        [flag, source, work_dir] if flag == "--smoke-test" => {
            let summary = run_desktop_smoke(Path::new(source), Path::new(work_dir));
            match summary {
                Ok(summary) => match serde_json::to_string_pretty(&summary) {
                    Ok(json) => {
                        println!("{json}");
                        Some(0)
                    }
                    Err(error) => {
                        eprintln!("desktop smoke summary serialization failed: {error}");
                        Some(1)
                    }
                },
                Err(error) => {
                    eprintln!("desktop smoke test failed: {error}");
                    Some(1)
                }
            }
        }
        [flag, ..] if flag == "--smoke-test" => {
            eprintln!("usage: musubicad-desktop --smoke-test <source> <work-dir>");
            Some(2)
        }
        _ => None,
    }
}

/// Start either a headless release check or the normal Tauri shell.
pub fn run_with_args(args: impl IntoIterator<Item = String>) {
    let args = args.into_iter().collect::<Vec<_>>();
    if let Some(code) = run_headless(&args) {
        if code != 0 {
            std::process::exit(code);
        }
        return;
    }
    run_gui();
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    run_with_args(std::env::args().skip(1));
}

fn run_gui() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .invoke_handler(tauri::generate_handler![
            list_document_features_cmd,
            plan_feature_edit_cmd,
            apply_feature_edit_cmd,
            inspect_sketches_cmd,
            inspect_sketch_curve_edit_cmd,
            review_proposal_cmd,
            apply_proposal_cmd,
            plan_condition_edit_cmd,
            apply_condition_edit_cmd,
            list_document_versions_cmd,
            compare_document_version_cmd,
            inspect_creation_forms_cmd,
            inspect_hole_creation_cmd,
            plan_hole_create_cmd,
            apply_hole_create_cmd,
            inspect_revolve_creation_cmd,
            plan_revolve_create_cmd,
            apply_revolve_create_cmd,
            inspect_fillet_creation_cmd,
            plan_fillet_create_cmd,
            apply_fillet_create_cmd,
            inspect_chamfer_creation_cmd,
            plan_chamfer_create_cmd,
            apply_chamfer_create_cmd,
            inspect_shell_creation_cmd,
            plan_shell_create_cmd,
            apply_shell_create_cmd,
            inspect_pattern_creation_cmd,
            plan_pattern_create_cmd,
            apply_pattern_create_cmd,
            inspect_loft_creation_cmd,
            plan_loft_create_cmd,
            apply_loft_create_cmd,
            inspect_sweep_creation_cmd,
            plan_sweep_create_cmd,
            apply_sweep_create_cmd,
            inspect_plane_creation_cmd,
            plan_plane_create_cmd,
            apply_plane_create_cmd,
            inspect_sketch_creation_cmd,
            plan_sketch_create_cmd,
            apply_sketch_create_cmd,
            plan_sketch_edit_cmd,
            apply_sketch_edit_cmd,
            plan_sketch_offset_cmd,
            apply_sketch_offset_cmd,
            plan_selection_edit_cmd,
            apply_selection_edit_cmd,
            list_templates,
            default_example_path,
            inspect_document_cmd,
            inspect_libraries_cmd,
            plan_library_insert_cmd,
            apply_library_insert_cmd,
            plan_library_override_cmd,
            apply_library_override_cmd,
            preview_document_cmd,
            inspect_regeneration_cmd,
            inspect_parameter_intent_cmd,
            inspect_reference_intent_cmd,
            create_template_document,
            create_empty_part_cmd,
            list_document_parameters_cmd,
            list_document_warnings_cmd,
            set_document_parameter_cmd,
            undo_document_cmd,
            redo_document_cmd,
            open_viewport_cmd,
            pick_document_cmd,
        ])
        .run(tauri::generate_context!())
        .expect("error while running MusubiCAD desktop");
}
