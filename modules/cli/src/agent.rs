//! `musubicad agent` JSON-RPC stdio server (Task-156+).

use std::io::{self, BufRead, Write};

use opencad_ai::{
    query_needs_scene, AgentApi, DesignQuery, ExplainParams, JsonRpcError, JsonRpcRequest,
    JsonRpcResponse, QueryParams,
};
use opencad_core::Result;
use opencad_file::{
    apply_patch_to_document, apply_patch_with_history, dry_run_patch_document, read_ocad,
    validate_ocad, write_ocad, DocumentHistory, DocumentHistoryState,
};

use crate::diff::{self, DiffOptions};
use crate::export;
use crate::mesh;
use crate::pick::{self, PickOptions};
use crate::plugin::{self, PluginHost};
use crate::regen::{self, RegenBodyParams, RegenResult};
use crate::review::verification_report;
use crate::scene_query;
use crate::topo_sync;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Document path parameters for file-backed RPC methods.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
pub struct DocumentPathParams {
    pub path: String,
}

/// Regeneration parameters for `opencad.regen_document`.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
pub struct DocumentRegenParams {
    pub path: String,
    #[serde(default)]
    pub sync_topo_refs: bool,
}

/// Patch a document on disk without writing changes.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
pub struct DocumentPatchParams {
    pub path: String,
    pub patch: opencad_ai::DesignPatch,
    #[serde(default)]
    pub history: Option<DocumentHistory>,
    /// Regenerate before and after the patch and check declared expected
    /// effects.  `patch_apply_document` refuses a patch that fails this
    /// check.  Defaults to `true`; set `false` only for staged authoring
    /// steps that are known not to regenerate yet.
    #[serde(default = "default_verify")]
    pub verify: bool,
}

fn default_verify() -> bool {
    true
}

/// Transport value for file-backed undo/redo methods. The history snapshots
/// are opaque to the Agent/UI client and must be returned unchanged between
/// commands except for the backend operation being requested.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
pub struct DocumentHistoryParams {
    pub path: String,
    pub history: DocumentHistory,
}

/// Export a document body to STL.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
pub struct DocumentExportParams {
    pub path: String,
    pub output: String,
}

/// Compare documents on disk or preview a patch against one document.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
pub struct DocumentDiffParams {
    pub before: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub after: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub patch: Option<opencad_ai::DesignPatch>,
    #[serde(default)]
    pub geometry: bool,
}

/// Query a document on disk.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
pub struct DocumentQueryParams {
    pub path: String,
    pub query: DesignQuery,
}

/// Pick a viewport target on a document at pixel coordinates.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
pub struct DocumentPickParams {
    pub path: String,
    pub x: f64,
    pub y: f64,
    #[serde(default = "default_pick_width")]
    pub width: u32,
    #[serde(default = "default_pick_height")]
    pub height: u32,
}

fn default_pick_width() -> u32 {
    crate::mesh::PREVIEW_WIDTH
}

fn default_pick_height() -> u32 {
    crate::mesh::PREVIEW_HEIGHT
}

/// Assign a semantic topo ref to a tessellated B-Rep face.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
pub struct DocumentAssignFaceRefParams {
    pub path: String,
    pub kernel_face_id: u64,
    pub ref_id: String,
    pub created_by: String,
    pub role: String,
    #[serde(default = "default_top_normal")]
    pub normal_m: [f32; 3],
}

fn default_top_normal() -> [f32; 3] {
    [0.0, 0.0, 1.0]
}

/// Summary returned by `opencad.inspect`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DocumentInspectResult {
    pub id: String,
    pub name: String,
    pub sketches: usize,
    pub features: usize,
    pub parameters: usize,
}

/// Parameters for deterministic plugin discovery.
#[derive(Debug, Clone, Default, PartialEq, Deserialize, Serialize)]
pub struct PluginListParams {}

/// Host-owned parameters for a linked plugin invocation.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
pub struct PluginInvokeParams {
    pub plugin_id: String,
    pub path: String,
    pub request: Value,
    #[serde(default)]
    pub dry_run: bool,
    #[serde(default)]
    pub output: Option<String>,
    #[serde(default)]
    pub history: Option<DocumentHistory>,
}

/// Dispatch JSON-RPC requests, including file-backed methods.
#[allow(dead_code)]
pub fn handle_agent_request(request: &JsonRpcRequest) -> JsonRpcResponse {
    let host = match PluginHost::with_builtins() {
        Ok(host) => host,
        Err(err) => {
            return JsonRpcResponse::error(
                request.id.clone(),
                JsonRpcError::application_error(err.to_string()),
            )
        }
    };
    handle_agent_request_with_plugins(request, &host)
}

/// Dispatch requests using an injected, non-global plugin host.
pub fn handle_agent_request_with_plugins(
    request: &JsonRpcRequest,
    host: &PluginHost,
) -> JsonRpcResponse {
    if request.jsonrpc != "2.0" {
        return JsonRpcResponse::error(
            request.id.clone(),
            JsonRpcError::invalid_request("jsonrpc must be '2.0'"),
        );
    }

    if let Some(response) = crate::robot_api::handle(request) {
        return response;
    }
    match request.method.as_str() {
        "opencad.list_features" | "opencad.plan_feature_edit" | "opencad.apply_feature_edit" => {
            handle_feature_editor(request)
        }
        "opencad.plan_selection_edit" | "opencad.apply_selection_edit" => {
            handle_selection_editor(request)
        }
        "opencad.inspect_selection_frame" => handle_inspect_selection_frame(request),
        "opencad.review_proposal" | "opencad.apply_proposal" => handle_proposal(request),
        "opencad.plan_condition_edit" | "opencad.apply_condition_edit" => {
            handle_condition_edit(request)
        }
        "opencad.list_document_versions" | "opencad.compare_document_version" => {
            handle_document_versions(request)
        }
        "opencad.inspect_creation_forms" => handle_creation_forms(request),
        "opencad.inspect_hole_creation"
        | "opencad.plan_hole_create"
        | "opencad.apply_hole_create" => handle_hole_creation(request),
        "opencad.inspect_revolve_creation"
        | "opencad.plan_revolve_create"
        | "opencad.apply_revolve_create" => handle_revolve_creation(request),
        "opencad.inspect_fillet_creation"
        | "opencad.plan_fillet_create"
        | "opencad.apply_fillet_create" => handle_fillet_creation(request),
        "opencad.inspect_chamfer_creation"
        | "opencad.plan_chamfer_create"
        | "opencad.apply_chamfer_create" => handle_chamfer_creation(request),
        "opencad.inspect_shell_creation"
        | "opencad.plan_shell_create"
        | "opencad.apply_shell_create" => handle_shell_creation(request),
        "opencad.inspect_pattern_creation"
        | "opencad.plan_pattern_create"
        | "opencad.apply_pattern_create" => handle_pattern_creation(request),
        "opencad.inspect_loft_creation"
        | "opencad.plan_loft_create"
        | "opencad.apply_loft_create" => handle_loft_creation(request),
        "opencad.inspect_sweep_creation"
        | "opencad.plan_sweep_create"
        | "opencad.apply_sweep_create" => handle_sweep_creation(request),
        "opencad.inspect_plane_creation"
        | "opencad.plan_plane_create"
        | "opencad.apply_plane_create" => handle_plane_creation(request),
        "opencad.plan_sketch_offset" | "opencad.apply_sketch_offset" => {
            handle_sketch_offset(request)
        }
        "opencad.inspect_sketch_creation"
        | "opencad.plan_sketch_create"
        | "opencad.apply_sketch_create" => handle_sketch_creation(request),
        "opencad.inspect_sketches"
        | "opencad.inspect_sketch_curve_edit"
        | "opencad.plan_sketch_edit"
        | "opencad.apply_sketch_edit" => handle_sketch_editor(request),
        "opencad.new_document" => handle_new_document(request),
        "opencad.inspect" => handle_inspect(request),
        "opencad.validate" => handle_validate(request),
        "opencad.patch_dry_run_document" => handle_patch_dry_run_document(request),
        "opencad.patch_apply_document" => handle_patch_apply_document(request),
        "opencad.history_undo_document" => handle_history_undo_document(request),
        "opencad.history_redo_document" => handle_history_redo_document(request),
        "opencad.regen_document" => handle_regen_document(request),
        "opencad.inspect_regeneration_document" => handle_inspect_regeneration_document(request),
        "opencad.regen" => handle_regen(request),
        "opencad.export" => handle_export(request),
        "opencad.bom_document" => handle_bom(request),
        "opencad.lib_list" | "opencad.lib_show" | "opencad.lib_search" | "opencad.lib_verify"
        | "opencad.lib_pin" => handle_lib(request),
        "opencad.inspect_libraries" => handle_inspect_libraries(request),
        "opencad.plan_library_insert" | "opencad.apply_library_insert" => {
            handle_library_insert(request)
        }
        "opencad.plan_library_override" | "opencad.apply_library_override" => {
            handle_library_override(request)
        }
        "opencad.inspect_dxf" => handle_inspect_dxf(request),
        "opencad.import_dxf" => handle_import_dxf(request),
        "opencad.import_stl" => handle_import_stl(request),
        "opencad.plan_offset" => handle_plan_offset(request),
        "opencad.inspect_articulation_source" => handle_inspect_articulation_source(request),
        "opencad.inspect_joint_pose" => handle_inspect_joint_pose(request),
        "opencad.inspect_projected_sketch" => handle_inspect_projected_sketch(request),
        "opencad.plan_curve_edit" => handle_plan_curve_edit(request),
        "opencad.preview_document" => handle_preview_document(request),
        "opencad.diff_document" => handle_diff_document(request),
        "opencad.query_document" => handle_query_document(request),
        "opencad.pick_document" => handle_pick_document(request),
        "opencad.sync_topo_refs_document" => handle_sync_topo_refs_document(request),
        "opencad.assign_face_ref_document" => handle_assign_face_ref_document(request),
        "opencad.explain_document" => handle_explain_document(request),
        "opencad.plugin_list" => handle_plugin_list(request, host),
        "opencad.plugin_invoke" => handle_plugin_invoke(request, host),
        _ => AgentApi.handle_request(request),
    }
}

/// Read JSON-RPC requests from stdin and write responses to stdout.
pub fn serve_stdio() -> Result<()> {
    let stdin = io::stdin();
    let mut stdout = io::stdout();
    let plugin_host = PluginHost::with_builtins()?;
    for line in stdin.lock().lines() {
        let line = line.map_err(|err| {
            opencad_core::OpenCadError::Other(format!("failed to read stdin: {err}"))
        })?;
        if line.trim().is_empty() {
            continue;
        }
        let response = match handle_json_line_with_documents(&line, &plugin_host) {
            Ok(response_line) => response_line,
            Err(err) => error_response_line(&line, err.to_string()),
        };
        writeln!(stdout, "{response}").map_err(|err| {
            opencad_core::OpenCadError::Other(format!("failed to write stdout: {err}"))
        })?;
        stdout.flush().map_err(|err| {
            opencad_core::OpenCadError::Other(format!("failed to flush stdout: {err}"))
        })?;
    }
    Ok(())
}

fn handle_json_line_with_documents(line: &str, host: &PluginHost) -> Result<String> {
    let request: JsonRpcRequest = serde_json::from_str(line).map_err(|err| {
        opencad_core::OpenCadError::validation(format!("invalid JSON-RPC: {err}"))
    })?;
    let response = handle_agent_request_with_plugins(&request, host);
    serde_json::to_string(&response).map_err(|err| {
        opencad_core::OpenCadError::Other(format!("failed to encode response: {err}"))
    })
}

fn error_response_line(line: &str, message: String) -> String {
    let id = serde_json::from_str::<JsonRpcRequest>(line)
        .map(|request| request.id)
        .unwrap_or(Value::Null);
    let response = JsonRpcResponse::error(id, JsonRpcError::parse_error(message));
    serde_json::to_string(&response).unwrap_or_else(|_| {
        r#"{"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":"response encoding failed"}}"#
            .into()
    })
}

fn handle_plugin_list(request: &JsonRpcRequest, host: &PluginHost) -> JsonRpcResponse {
    if let Err(err) = serde_json::from_value::<PluginListParams>(request.params.clone()) {
        return JsonRpcResponse::error(
            request.id.clone(),
            JsonRpcError::invalid_params(err.to_string()),
        );
    }
    JsonRpcResponse::success(
        request.id.clone(),
        serde_json::json!({ "plugins": host.list() }),
    )
}

fn handle_plugin_invoke(request: &JsonRpcRequest, host: &PluginHost) -> JsonRpcResponse {
    let params = match serde_json::from_value::<PluginInvokeParams>(request.params.clone()) {
        Ok(params) => params,
        Err(err) => {
            return JsonRpcResponse::error(
                request.id.clone(),
                JsonRpcError::invalid_params(err.to_string()),
            )
        }
    };
    match plugin::invoke_plugin_on_path(
        host,
        &params.plugin_id,
        &params.path,
        params.request,
        params.dry_run,
        params.output.as_deref(),
        params.history,
    ) {
        Ok(result) => match serde_json::to_value(result) {
            Ok(value) => JsonRpcResponse::success(request.id.clone(), value),
            Err(err) => JsonRpcResponse::error(
                request.id.clone(),
                JsonRpcError::application_error(err.to_string()),
            ),
        },
        Err(err) => JsonRpcResponse::error(
            request.id.clone(),
            JsonRpcError::application_error(err.to_string()),
        ),
    }
}

/// `opencad.new_document` (MCAD-P15-018): an empty document at a new path.
fn handle_new_document(request: &JsonRpcRequest) -> JsonRpcResponse {
    let params = match serde_json::from_value::<opencad_desktop::new_document::NewDocument>(
        request.params.clone(),
    ) {
        Ok(params) => params,
        Err(err) => {
            return JsonRpcResponse::error(
                request.id.clone(),
                JsonRpcError::invalid_params(err.to_string()),
            )
        }
    };
    let result = opencad_desktop::new_document::create_empty_document(&params)
        .and_then(|created| Ok(serde_json::to_value(created)?));
    match result {
        Ok(value) => JsonRpcResponse::success(request.id.clone(), value),
        Err(err) => JsonRpcResponse::error(
            request.id.clone(),
            JsonRpcError::application_error(err.to_string()),
        ),
    }
}

fn handle_inspect(request: &JsonRpcRequest) -> JsonRpcResponse {
    let params = match serde_json::from_value::<DocumentPathParams>(request.params.clone()) {
        Ok(params) => params,
        Err(err) => {
            return JsonRpcResponse::error(
                request.id.clone(),
                JsonRpcError::invalid_params(err.to_string()),
            );
        }
    };
    match read_ocad(&params.path) {
        Ok(doc) => {
            let result = DocumentInspectResult {
                id: doc.metadata.id.as_str().to_string(),
                name: doc.metadata.name.clone(),
                sketches: doc.sketches.len(),
                features: doc.feature_nodes.len(),
                parameters: doc
                    .parameters
                    .evaluation_order()
                    .map(|p| p.len())
                    .unwrap_or(0),
            };
            match serde_json::to_value(result) {
                Ok(value) => JsonRpcResponse::success(request.id.clone(), value),
                Err(err) => JsonRpcResponse::error(
                    request.id.clone(),
                    JsonRpcError::application_error(err.to_string()),
                ),
            }
        }
        Err(err) => JsonRpcResponse::error(
            request.id.clone(),
            JsonRpcError::application_error(err.to_string()),
        ),
    }
}

fn handle_validate(request: &JsonRpcRequest) -> JsonRpcResponse {
    let params = match serde_json::from_value::<DocumentPathParams>(request.params.clone()) {
        Ok(params) => params,
        Err(err) => {
            return JsonRpcResponse::error(
                request.id.clone(),
                JsonRpcError::invalid_params(err.to_string()),
            );
        }
    };
    match validate_ocad(&params.path) {
        Ok(doc) => JsonRpcResponse::success(
            request.id.clone(),
            serde_json::json!({
                "valid": true,
                "path": params.path,
                "warnings": opencad_file::document_warnings(&doc),
            }),
        ),
        Err(err) => JsonRpcResponse::error(
            request.id.clone(),
            JsonRpcError::application_error(err.to_string()),
        ),
    }
}

fn handle_patch_dry_run_document(request: &JsonRpcRequest) -> JsonRpcResponse {
    let params = match serde_json::from_value::<DocumentPatchParams>(request.params.clone()) {
        Ok(params) => params,
        Err(err) => {
            return JsonRpcResponse::error(
                request.id.clone(),
                JsonRpcError::invalid_params(err.to_string()),
            );
        }
    };
    let doc = match read_ocad(&params.path) {
        Ok(doc) => doc,
        Err(err) => {
            return JsonRpcResponse::error(
                request.id.clone(),
                JsonRpcError::application_error(err.to_string()),
            );
        }
    };
    let report = dry_run_patch_document(&doc, &params.patch);
    // Geometry is only worth checking once the patch itself is valid.
    let point_effect = params.patch.expected_effects.iter().any(|effect| {
        matches!(
            effect,
            opencad_ai::ExpectedEffect::SketchPointPosition { .. }
        )
    });
    let verification = ((params.verify
        || point_effect
        || crate::review::requires_physical_feature_verification(&doc, &params.patch))
        && !report.validation.has_errors())
    .then(|| verification_report(&params.path, &doc, &params.patch));
    match serde_json::to_value(report) {
        Ok(mut value) => {
            if let (Some(object), Some(verification)) = (value.as_object_mut(), verification) {
                match serde_json::to_value(verification) {
                    Ok(verification) => {
                        object.insert("verification".into(), verification);
                    }
                    Err(err) => {
                        return JsonRpcResponse::error(
                            request.id.clone(),
                            JsonRpcError::application_error(err.to_string()),
                        );
                    }
                }
            }
            JsonRpcResponse::success(request.id.clone(), value)
        }
        Err(err) => JsonRpcResponse::error(
            request.id.clone(),
            JsonRpcError::application_error(err.to_string()),
        ),
    }
}

fn handle_patch_apply_document(request: &JsonRpcRequest) -> JsonRpcResponse {
    let params = match serde_json::from_value::<DocumentPatchParams>(request.params.clone()) {
        Ok(params) => params,
        Err(err) => {
            return JsonRpcResponse::error(
                request.id.clone(),
                JsonRpcError::invalid_params(err.to_string()),
            );
        }
    };
    let mut doc = match read_ocad(&params.path) {
        Ok(doc) => doc,
        Err(err) => {
            return JsonRpcResponse::error(
                request.id.clone(),
                JsonRpcError::application_error(err.to_string()),
            );
        }
    };
    let point_effect = params.patch.expected_effects.iter().any(|effect| {
        matches!(
            effect,
            opencad_ai::ExpectedEffect::SketchPointPosition { .. }
        )
    });
    let dependencies =
        match crate::articulation::before_verification(&params.path, &doc, &params.patch) {
            Ok(value) => value,
            Err(error) => {
                return JsonRpcResponse::error(
                    request.id.clone(),
                    JsonRpcError::application_error(error.to_string()),
                )
            }
        };
    let original = doc.clone();
    let verification = if params.verify
        || point_effect
        || dependencies.is_some()
        || crate::review::requires_physical_feature_verification(&doc, &params.patch)
    {
        let verification = verification_report(&params.path, &doc, &params.patch);
        if !verification.passed {
            return JsonRpcResponse::error(
                request.id.clone(),
                JsonRpcError::application_error(format!(
                    "patch rejected; the document was not changed: {}",
                    verification.failure_summary()
                )),
            );
        }
        Some(verification)
    } else {
        None
    };
    let mut warnings = dry_run_patch_document(&doc, &params.patch)
        .validation
        .messages
        .into_iter()
        .filter(|message| message.level == opencad_core::ValidationLevel::Warning)
        .collect::<Vec<_>>();
    if let Some(evidence) = verification.as_ref().and_then(|v| v.evidence.as_ref()) {
        warnings.extend(evidence.warnings.iter().cloned());
    }
    let mut history = params.history.unwrap_or_default();
    if let Err(err) =
        apply_patch_with_history(&mut doc, &params.patch, &mut history, "Apply DesignPatch")
    {
        return JsonRpcResponse::error(
            request.id.clone(),
            JsonRpcError::application_error(err.to_string()),
        );
    }
    if let Some(dependencies) = &dependencies {
        if let Err(err) = crate::articulation::ensure_sources_unchanged(
            &params.path,
            &original,
            &doc,
            dependencies,
        ) {
            return JsonRpcResponse::error(
                request.id.clone(),
                JsonRpcError::application_error(err.to_string()),
            );
        }
    }
    if let Err(err) = write_ocad(&params.path, &doc) {
        return JsonRpcResponse::error(
            request.id.clone(),
            JsonRpcError::application_error(err.to_string()),
        );
    }
    let state = DocumentHistoryState::new(history);
    match serde_json::to_value(state) {
        Ok(mut value) => {
            if let Some(object) = value.as_object_mut() {
                object.insert("patched".into(), serde_json::json!(params.path));
                object.insert("warnings".into(), serde_json::json!(warnings));
                if let Some(verification) = verification {
                    object.insert(
                        "verification".into(),
                        serde_json::to_value(verification).unwrap_or(Value::Null),
                    );
                }
            }
            JsonRpcResponse::success(request.id.clone(), value)
        }
        Err(err) => JsonRpcResponse::error(
            request.id.clone(),
            JsonRpcError::application_error(err.to_string()),
        ),
    }
}

/// GPU-free PNG preview, returned as base64 with a summary (ADR-031).
fn handle_preview_document(request: &JsonRpcRequest) -> JsonRpcResponse {
    let params =
        match serde_json::from_value::<crate::preview::PreviewParams>(request.params.clone()) {
            Ok(params) => params,
            Err(err) => {
                return JsonRpcResponse::error(
                    request.id.clone(),
                    JsonRpcError::invalid_params(err.to_string()),
                );
            }
        };
    match crate::preview::preview_document(&params) {
        Ok((png, summary)) => {
            use base64::Engine as _;
            let mut value = serde_json::to_value(summary).unwrap_or(Value::Null);
            if let Some(object) = value.as_object_mut() {
                object.insert(
                    "png_base64".into(),
                    Value::String(base64::engine::general_purpose::STANDARD.encode(png)),
                );
            }
            JsonRpcResponse::success(request.id.clone(), value)
        }
        Err(err) => JsonRpcResponse::error(
            request.id.clone(),
            JsonRpcError::application_error(err.to_string()),
        ),
    }
}

fn handle_history_undo_document(request: &JsonRpcRequest) -> JsonRpcResponse {
    handle_history_document(request, HistoryDirection::Undo)
}

fn handle_history_redo_document(request: &JsonRpcRequest) -> JsonRpcResponse {
    handle_history_document(request, HistoryDirection::Redo)
}

#[derive(Clone, Copy)]
enum HistoryDirection {
    Undo,
    Redo,
}

fn handle_history_document(
    request: &JsonRpcRequest,
    direction: HistoryDirection,
) -> JsonRpcResponse {
    let params = match serde_json::from_value::<DocumentHistoryParams>(request.params.clone()) {
        Ok(params) => params,
        Err(err) => {
            return JsonRpcResponse::error(
                request.id.clone(),
                JsonRpcError::invalid_params(err.to_string()),
            );
        }
    };
    let mut doc = match read_ocad(&params.path) {
        Ok(doc) => doc,
        Err(err) => {
            return JsonRpcResponse::error(
                request.id.clone(),
                JsonRpcError::application_error(err.to_string()),
            );
        }
    };
    if doc.metadata.kind == opencad_core::DocumentKind::Part {
        let result = match direction {
            HistoryDirection::Undo => {
                opencad_desktop::undo_document_with_history(&params.path, params.history)
            }
            HistoryDirection::Redo => {
                opencad_desktop::redo_document_with_history(&params.path, params.history)
            }
        }
        .and_then(|state| serde_json::to_value(state).map_err(Into::into));
        return match result {
            Ok(value) => JsonRpcResponse::success(request.id.clone(), value),
            Err(err) => JsonRpcResponse::error(
                request.id.clone(),
                JsonRpcError::application_error(err.to_string()),
            ),
        };
    }
    let original = doc.clone();
    let mut history = params.history;
    let result = match direction {
        HistoryDirection::Undo => history.undo(&mut doc),
        HistoryDirection::Redo => history.redo(&mut doc),
    };
    if let Err(err) = result {
        return JsonRpcResponse::error(
            request.id.clone(),
            JsonRpcError::application_error(err.to_string()),
        );
    }
    if original
        .assembly
        .as_ref()
        .is_some_and(|m| m.has_articulations())
        || doc.assembly.as_ref().is_some_and(|m| m.has_articulations())
    {
        let verified = (|| -> opencad_core::Result<()> {
            let snapshot =
                opencad_file::snapshot_assembly_sources(std::path::Path::new(&params.path), &doc)?;
            regen::regen_ocad_document(&params.path, &doc)?;
            crate::articulation::ensure_sources_unchanged(&params.path, &original, &doc, &snapshot)
        })();
        if let Err(err) = verified {
            return JsonRpcResponse::error(
                request.id.clone(),
                JsonRpcError::application_error(err.to_string()),
            );
        }
    }
    if let Err(err) = write_ocad(&params.path, &doc) {
        return JsonRpcResponse::error(
            request.id.clone(),
            JsonRpcError::application_error(err.to_string()),
        );
    }
    let state = DocumentHistoryState::new(history);
    match serde_json::to_value(state) {
        Ok(value) => JsonRpcResponse::success(request.id.clone(), value),
        Err(err) => JsonRpcResponse::error(
            request.id.clone(),
            JsonRpcError::application_error(err.to_string()),
        ),
    }
}

fn handle_regen_document(request: &JsonRpcRequest) -> JsonRpcResponse {
    let params = match serde_json::from_value::<DocumentRegenParams>(request.params.clone()) {
        Ok(params) => params,
        Err(err) => {
            return JsonRpcResponse::error(
                request.id.clone(),
                JsonRpcError::invalid_params(err.to_string()),
            );
        }
    };
    match regen::regen_document(&params.path, params.sync_topo_refs) {
        Ok(summary) => match serde_json::to_value(RegenResult::from(summary)) {
            Ok(value) => JsonRpcResponse::success(request.id.clone(), value),
            Err(err) => JsonRpcResponse::error(
                request.id.clone(),
                JsonRpcError::application_error(err.to_string()),
            ),
        },
        Err(err) => JsonRpcResponse::error(
            request.id.clone(),
            JsonRpcError::application_error(err.to_string()),
        ),
    }
}

fn handle_inspect_regeneration_document(request: &JsonRpcRequest) -> JsonRpcResponse {
    let params = match serde_json::from_value::<DocumentPathParams>(request.params.clone()) {
        Ok(params) => params,
        Err(err) => {
            return JsonRpcResponse::error(
                request.id.clone(),
                JsonRpcError::invalid_params(err.to_string()),
            );
        }
    };
    match regen::inspect_document_regeneration(&params.path)
        .and_then(|result| serde_json::to_value(result).map_err(Into::into))
    {
        Ok(value) => JsonRpcResponse::success(request.id.clone(), value),
        Err(err) => JsonRpcResponse::error(
            request.id.clone(),
            JsonRpcError::application_error(err.to_string()),
        ),
    }
}

fn handle_regen(request: &JsonRpcRequest) -> JsonRpcResponse {
    let params = match serde_json::from_value::<RegenBodyParams>(request.params.clone()) {
        Ok(params) => params,
        Err(err) => {
            return JsonRpcResponse::error(
                request.id.clone(),
                JsonRpcError::invalid_params(err.to_string()),
            );
        }
    };
    match regen::regen_body(&params) {
        Ok(summary) => match serde_json::to_value(RegenResult::from(summary)) {
            Ok(value) => JsonRpcResponse::success(request.id.clone(), value),
            Err(err) => JsonRpcResponse::error(
                request.id.clone(),
                JsonRpcError::application_error(err.to_string()),
            ),
        },
        Err(err) => JsonRpcResponse::error(
            request.id.clone(),
            JsonRpcError::application_error(err.to_string()),
        ),
    }
}

fn handle_inspect_dxf(request: &JsonRpcRequest) -> JsonRpcResponse {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Params {
        dxf_path: String,
    }
    let params = match serde_json::from_value::<Params>(request.params.clone()) {
        Ok(params) => params,
        Err(e) => {
            return JsonRpcResponse::error(
                request.id.clone(),
                JsonRpcError::invalid_params(e.to_string()),
            )
        }
    };
    match crate::dxf_import::inspect_dxf_file(&params.dxf_path)
        .and_then(|r| serde_json::to_value(r).map_err(Into::into))
    {
        Ok(value) => JsonRpcResponse::success(request.id.clone(), value),
        Err(e) => JsonRpcResponse::error(
            request.id.clone(),
            JsonRpcError::application_error(e.to_string()),
        ),
    }
}
fn handle_import_dxf(request: &JsonRpcRequest) -> JsonRpcResponse {
    let params =
        match serde_json::from_value::<crate::dxf_import::ImportDxfRequest>(request.params.clone())
        {
            Ok(params) => params,
            Err(e) => {
                return JsonRpcResponse::error(
                    request.id.clone(),
                    JsonRpcError::invalid_params(e.to_string()),
                )
            }
        };
    match crate::dxf_import::import_dxf(&params)
        .and_then(|r| serde_json::to_value(r).map_err(Into::into))
    {
        Ok(value) => JsonRpcResponse::success(request.id.clone(), value),
        Err(e) => JsonRpcResponse::error(
            request.id.clone(),
            JsonRpcError::application_error(e.to_string()),
        ),
    }
}

fn handle_import_stl(request: &JsonRpcRequest) -> JsonRpcResponse {
    let params =
        match serde_json::from_value::<crate::stl_import::ImportStlRequest>(request.params.clone())
        {
            Ok(params) => params,
            Err(e) => {
                return JsonRpcResponse::error(
                    request.id.clone(),
                    JsonRpcError::invalid_params(e.to_string()),
                )
            }
        };
    match crate::stl_import::import_stl(&params)
        .and_then(|r| serde_json::to_value(r).map_err(Into::into))
    {
        Ok(value) => JsonRpcResponse::success(request.id.clone(), value),
        Err(e) => JsonRpcResponse::error(
            request.id.clone(),
            JsonRpcError::application_error(e.to_string()),
        ),
    }
}

fn handle_plan_curve_edit(request: &JsonRpcRequest) -> JsonRpcResponse {
    let params = match serde_json::from_value::<crate::curve_edit::PlanCurveEditRequest>(
        request.params.clone(),
    ) {
        Ok(p) => p,
        Err(e) => {
            return JsonRpcResponse::error(
                request.id.clone(),
                JsonRpcError::invalid_params(e.to_string()),
            )
        }
    };
    match crate::curve_edit::plan(&params).and_then(|p| serde_json::to_value(p).map_err(Into::into))
    {
        Ok(value) => JsonRpcResponse::success(request.id.clone(), value),
        Err(e) => JsonRpcResponse::error(
            request.id.clone(),
            JsonRpcError::application_error(e.to_string()),
        ),
    }
}

fn handle_inspect_articulation_source(request: &JsonRpcRequest) -> JsonRpcResponse {
    let params = match serde_json::from_value::<crate::articulation::SourceRequest>(
        request.params.clone(),
    ) {
        Ok(params) => params,
        Err(e) => {
            return JsonRpcResponse::error(
                request.id.clone(),
                JsonRpcError::invalid_params(e.to_string()),
            )
        }
    };
    match crate::articulation::inspect(&params)
        .and_then(|p| serde_json::to_value(p).map_err(Into::into))
    {
        Ok(value) => JsonRpcResponse::success(request.id.clone(), value),
        Err(e) => JsonRpcResponse::error(
            request.id.clone(),
            JsonRpcError::application_error(e.to_string()),
        ),
    }
}

fn handle_inspect_joint_pose(request: &JsonRpcRequest) -> JsonRpcResponse {
    let params =
        match serde_json::from_value::<crate::joint_pose::JointPoseRequest>(request.params.clone())
        {
            Ok(params) => params,
            Err(e) => {
                return JsonRpcResponse::error(
                    request.id.clone(),
                    JsonRpcError::invalid_params(e.to_string()),
                )
            }
        };
    match crate::joint_pose::inspect(&params)
        .and_then(|p| serde_json::to_value(p).map_err(Into::into))
    {
        Ok(value) => JsonRpcResponse::success(request.id.clone(), value),
        Err(e) => JsonRpcResponse::error(
            request.id.clone(),
            JsonRpcError::application_error(e.to_string()),
        ),
    }
}

fn handle_inspect_projected_sketch(request: &JsonRpcRequest) -> JsonRpcResponse {
    let params = match serde_json::from_value::<
        crate::projected_sketch::InspectProjectedSketchRequest,
    >(request.params.clone())
    {
        Ok(p) => p,
        Err(e) => {
            return JsonRpcResponse::error(
                request.id.clone(),
                JsonRpcError::invalid_params(e.to_string()),
            )
        }
    };
    match crate::projected_sketch::inspect(&params)
        .and_then(|p| serde_json::to_value(p).map_err(Into::into))
    {
        Ok(value) => JsonRpcResponse::success(request.id.clone(), value),
        Err(e) => JsonRpcResponse::error(
            request.id.clone(),
            JsonRpcError::application_error(e.to_string()),
        ),
    }
}

fn handle_plan_offset(request: &JsonRpcRequest) -> JsonRpcResponse {
    let params =
        match serde_json::from_value::<crate::offset::PlanOffsetRequest>(request.params.clone()) {
            Ok(p) => p,
            Err(e) => {
                return JsonRpcResponse::error(
                    request.id.clone(),
                    JsonRpcError::invalid_params(e.to_string()),
                )
            }
        };
    match crate::offset::plan(&params).and_then(|p| serde_json::to_value(p).map_err(Into::into)) {
        Ok(value) => JsonRpcResponse::success(request.id.clone(), value),
        Err(e) => JsonRpcResponse::error(
            request.id.clone(),
            JsonRpcError::application_error(e.to_string()),
        ),
    }
}

fn handle_bom(request: &JsonRpcRequest) -> JsonRpcResponse {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Params {
        path: String,
        #[serde(default)]
        output: Option<String>,
    }
    let params = match serde_json::from_value::<Params>(request.params.clone()) {
        Ok(params) => params,
        Err(err) => {
            return JsonRpcResponse::error(
                request.id.clone(),
                JsonRpcError::invalid_params(err.to_string()),
            )
        }
    };
    match crate::bom::query_bom(&params.path, params.output.as_deref())
        .and_then(|r| serde_json::to_value(r).map_err(Into::into))
    {
        Ok(value) => JsonRpcResponse::success(request.id.clone(), value),
        Err(err) => JsonRpcResponse::error(
            request.id.clone(),
            JsonRpcError::application_error(err.to_string()),
        ),
    }
}

/// `opencad.lib_*` (ADR-113, MCAD-P18-008): the same operations and
/// arguments as `musubicad lib`, with an explicit `project_root`.
fn handle_lib(request: &JsonRpcRequest) -> JsonRpcResponse {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Params {
        project_root: String,
        #[serde(default)]
        reference: Option<String>,
        #[serde(default)]
        query: Option<String>,
        #[serde(default)]
        nickname: Option<String>,
    }
    let invalid = |message: String| {
        JsonRpcResponse::error(request.id.clone(), JsonRpcError::invalid_params(message))
    };
    let params = match serde_json::from_value::<Params>(request.params.clone()) {
        Ok(params) => params,
        Err(err) => return invalid(err.to_string()),
    };
    let root = std::path::Path::new(&params.project_root);
    let required = |value: &Option<String>, name: &str| {
        value
            .clone()
            .ok_or_else(|| format!("{} requires '{name}'", request.method))
    };
    let allowed: &[&str] = match request.method.as_str() {
        "opencad.lib_show" => &["reference"],
        "opencad.lib_search" => &["query"],
        "opencad.lib_verify" | "opencad.lib_pin" => &["nickname"],
        _ => &[],
    };
    for (name, value) in [
        ("reference", &params.reference),
        ("query", &params.query),
        ("nickname", &params.nickname),
    ] {
        if value.is_some() && !allowed.contains(&name) {
            return invalid(format!("{} does not take '{name}'", request.method));
        }
    }
    use opencad_desktop::libraries as lib;
    let result = match request.method.as_str() {
        "opencad.lib_list" => lib::list_libraries(root).and_then(to_json),
        "opencad.lib_show" => match required(&params.reference, "reference") {
            Ok(reference) => lib::show_entry(root, &reference).and_then(to_json),
            Err(message) => return invalid(message),
        },
        "opencad.lib_search" => match required(&params.query, "query") {
            Ok(query) => lib::search_libraries(root, &query).and_then(to_json),
            Err(message) => return invalid(message),
        },
        "opencad.lib_verify" => {
            lib::verify_libraries(root, params.nickname.as_deref()).and_then(to_json)
        }
        _ => match required(&params.nickname, "nickname") {
            Ok(nickname) => lib::pin_library(root, &nickname).and_then(to_json),
            Err(message) => return invalid(message),
        },
    };
    match result {
        Ok(value) => JsonRpcResponse::success(request.id.clone(), value),
        Err(err) => JsonRpcResponse::error(
            request.id.clone(),
            JsonRpcError::application_error(err.to_string()),
        ),
    }
}

fn to_json(value: impl serde::Serialize) -> opencad_core::Result<serde_json::Value> {
    serde_json::to_value(value).map_err(Into::into)
}

fn handle_export(request: &JsonRpcRequest) -> JsonRpcResponse {
    let params = match serde_json::from_value::<DocumentExportParams>(request.params.clone()) {
        Ok(params) => params,
        Err(err) => {
            return JsonRpcResponse::error(
                request.id.clone(),
                JsonRpcError::invalid_params(err.to_string()),
            );
        }
    };
    match export::export_document(&params.path, &params.output) {
        Ok(summary) => match serde_json::to_value(summary) {
            Ok(value) => JsonRpcResponse::success(request.id.clone(), value),
            Err(err) => JsonRpcResponse::error(
                request.id.clone(),
                JsonRpcError::application_error(err.to_string()),
            ),
        },
        Err(err) => JsonRpcResponse::error(
            request.id.clone(),
            JsonRpcError::application_error(err.to_string()),
        ),
    }
}

fn handle_diff_document(request: &JsonRpcRequest) -> JsonRpcResponse {
    let params = match serde_json::from_value::<DocumentDiffParams>(request.params.clone()) {
        Ok(params) => params,
        Err(err) => {
            return JsonRpcResponse::error(
                request.id.clone(),
                JsonRpcError::invalid_params(err.to_string()),
            );
        }
    };

    if params.after.is_some() && params.patch.is_some() {
        return JsonRpcResponse::error(
            request.id.clone(),
            JsonRpcError::invalid_params("provide either 'after' or 'patch', not both"),
        );
    }
    if params.after.is_none() && params.patch.is_none() {
        return JsonRpcResponse::error(
            request.id.clone(),
            JsonRpcError::invalid_params("provide either 'after' or 'patch'"),
        );
    }

    let before = match read_ocad(&params.before) {
        Ok(doc) => doc,
        Err(err) => {
            return JsonRpcResponse::error(
                request.id.clone(),
                JsonRpcError::application_error(err.to_string()),
            );
        }
    };

    let after = if let Some(after_path) = params.after {
        match read_ocad(&after_path) {
            Ok(doc) => doc,
            Err(err) => {
                return JsonRpcResponse::error(
                    request.id.clone(),
                    JsonRpcError::application_error(err.to_string()),
                );
            }
        }
    } else {
        let patch = params.patch.expect("patch checked above");
        let mut after = before.clone();
        if let Err(err) = apply_patch_to_document(&mut after, &patch) {
            return JsonRpcResponse::error(
                request.id.clone(),
                JsonRpcError::application_error(err.to_string()),
            );
        }
        after
    };

    match diff::build_document_diff(
        &before,
        &after,
        DiffOptions {
            json: false,
            geometry: params.geometry,
        },
    ) {
        Ok(diff) => match serde_json::to_value(diff) {
            Ok(value) => JsonRpcResponse::success(request.id.clone(), value),
            Err(err) => JsonRpcResponse::error(
                request.id.clone(),
                JsonRpcError::application_error(err.to_string()),
            ),
        },
        Err(err) => JsonRpcResponse::error(
            request.id.clone(),
            JsonRpcError::application_error(err.to_string()),
        ),
    }
}

fn handle_query_document(request: &JsonRpcRequest) -> JsonRpcResponse {
    let params = match serde_json::from_value::<DocumentQueryParams>(request.params.clone()) {
        Ok(params) => params,
        Err(err) => {
            return JsonRpcResponse::error(
                request.id.clone(),
                JsonRpcError::invalid_params(err.to_string()),
            );
        }
    };
    match read_ocad(&params.path) {
        Ok(doc) => {
            let scene = if query_needs_scene(&params.query) {
                match mesh::load_view_data(&params.path) {
                    Ok(data) => Some(scene_query::build_scene_query_context(&data)),
                    Err(err) => {
                        return JsonRpcResponse::error(
                            request.id.clone(),
                            JsonRpcError::application_error(err.to_string()),
                        );
                    }
                }
            } else {
                None
            };
            let query_params = QueryParams {
                scene,
                ..doc.into_query_params(params.query)
            };
            match AgentApi.query(query_params) {
                Ok(result) => match serde_json::to_value(result) {
                    Ok(value) => JsonRpcResponse::success(request.id.clone(), value),
                    Err(err) => JsonRpcResponse::error(
                        request.id.clone(),
                        JsonRpcError::application_error(err.to_string()),
                    ),
                },
                Err(err) => JsonRpcResponse::error(
                    request.id.clone(),
                    JsonRpcError::application_error(err.to_string()),
                ),
            }
        }
        Err(err) => JsonRpcResponse::error(
            request.id.clone(),
            JsonRpcError::application_error(err.to_string()),
        ),
    }
}

fn handle_pick_document(request: &JsonRpcRequest) -> JsonRpcResponse {
    let params = match serde_json::from_value::<DocumentPickParams>(request.params.clone()) {
        Ok(params) => params,
        Err(err) => {
            return JsonRpcResponse::error(
                request.id.clone(),
                JsonRpcError::invalid_params(err.to_string()),
            );
        }
    };
    let options = PickOptions {
        x: params.x,
        y: params.y,
        width: params.width,
        height: params.height,
    };
    match pick::pick_document(&params.path, &options) {
        Ok(result) => match serde_json::to_value(result) {
            Ok(value) => JsonRpcResponse::success(request.id.clone(), value),
            Err(err) => JsonRpcResponse::error(
                request.id.clone(),
                JsonRpcError::application_error(err.to_string()),
            ),
        },
        Err(err) => JsonRpcResponse::error(
            request.id.clone(),
            JsonRpcError::application_error(err.to_string()),
        ),
    }
}

fn handle_sync_topo_refs_document(request: &JsonRpcRequest) -> JsonRpcResponse {
    let params = match serde_json::from_value::<DocumentPathParams>(request.params.clone()) {
        Ok(params) => params,
        Err(err) => {
            return JsonRpcResponse::error(
                request.id.clone(),
                JsonRpcError::invalid_params(err.to_string()),
            );
        }
    };
    match topo_sync::sync_topo_refs_document(&params.path) {
        Ok(added) => {
            JsonRpcResponse::success(request.id.clone(), serde_json::json!({ "added": added }))
        }
        Err(err) => JsonRpcResponse::error(
            request.id.clone(),
            JsonRpcError::application_error(err.to_string()),
        ),
    }
}

fn handle_assign_face_ref_document(request: &JsonRpcRequest) -> JsonRpcResponse {
    let params = match serde_json::from_value::<DocumentAssignFaceRefParams>(request.params.clone())
    {
        Ok(params) => params,
        Err(err) => {
            return JsonRpcResponse::error(
                request.id.clone(),
                JsonRpcError::invalid_params(err.to_string()),
            );
        }
    };
    match topo_sync::assign_face_ref_document(
        &params.path,
        params.kernel_face_id,
        &params.ref_id,
        &params.created_by,
        &params.role,
        params.normal_m,
    ) {
        Ok(topo_ref) => match serde_json::to_value(topo_ref) {
            Ok(value) => JsonRpcResponse::success(request.id.clone(), value),
            Err(err) => JsonRpcResponse::error(
                request.id.clone(),
                JsonRpcError::application_error(err.to_string()),
            ),
        },
        Err(err) => JsonRpcResponse::error(
            request.id.clone(),
            JsonRpcError::application_error(err.to_string()),
        ),
    }
}

/// `opencad.inspect_libraries` (ADR-114, MCAD-P19-002): the read-only part
/// library panel state of one assembly, shared with the desktop app.
fn handle_inspect_libraries(request: &JsonRpcRequest) -> JsonRpcResponse {
    let params = match serde_json::from_value::<DocumentPathParams>(request.params.clone()) {
        Ok(params) => params,
        Err(err) => {
            return JsonRpcResponse::error(
                request.id.clone(),
                JsonRpcError::invalid_params(err.to_string()),
            );
        }
    };
    match opencad_desktop::libraries::inspect_libraries(std::path::Path::new(&params.path))
        .and_then(to_json)
    {
        Ok(value) => JsonRpcResponse::success(request.id.clone(), value),
        Err(err) => JsonRpcResponse::error(
            request.id.clone(),
            JsonRpcError::application_error(err.to_string()),
        ),
    }
}

/// `opencad.plan_library_insert` / `opencad.apply_library_insert` (ADR-114
/// §3, MCAD-P19-003): the same verified insert as the desktop app.
fn handle_library_insert(request: &JsonRpcRequest) -> JsonRpcResponse {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Params {
        path: String,
        insert: opencad_desktop::library_insert::LibraryInsert,
        history: Option<opencad_file::DocumentHistory>,
    }
    let params = match serde_json::from_value::<Params>(request.params.clone()) {
        Ok(params) => params,
        Err(err) => {
            return JsonRpcResponse::error(
                request.id.clone(),
                JsonRpcError::invalid_params(err.to_string()),
            );
        }
    };
    use opencad_desktop::library_insert::{
        apply_document_library_insert, plan_document_library_insert,
    };
    let path = std::path::Path::new(&params.path);
    let result = if request.method == "opencad.plan_library_insert" {
        if params.history.is_some() {
            return JsonRpcResponse::error(
                request.id.clone(),
                JsonRpcError::invalid_params("plan_library_insert does not take 'history'"),
            );
        }
        plan_document_library_insert(path, &params.insert).and_then(to_json)
    } else {
        apply_document_library_insert(path, &params.insert, params.history).and_then(to_json)
    };
    match result {
        Ok(value) => JsonRpcResponse::success(request.id.clone(), value),
        Err(err) => JsonRpcResponse::error(
            request.id.clone(),
            JsonRpcError::application_error(err.to_string()),
        ),
    }
}

/// `opencad.plan_library_override` / `opencad.apply_library_override`
/// (ADR-114 §4, MCAD-P19-004): the same verified override edit as the
/// desktop app.
fn handle_library_override(request: &JsonRpcRequest) -> JsonRpcResponse {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Params {
        path: String,
        edit: opencad_desktop::library_override::LibraryOverride,
        history: Option<opencad_file::DocumentHistory>,
    }
    let params = match serde_json::from_value::<Params>(request.params.clone()) {
        Ok(params) => params,
        Err(err) => {
            return JsonRpcResponse::error(
                request.id.clone(),
                JsonRpcError::invalid_params(err.to_string()),
            );
        }
    };
    use opencad_desktop::library_override::{
        apply_document_library_override, plan_document_library_override,
    };
    let path = std::path::Path::new(&params.path);
    let result = if request.method == "opencad.plan_library_override" {
        if params.history.is_some() {
            return JsonRpcResponse::error(
                request.id.clone(),
                JsonRpcError::invalid_params("plan_library_override does not take 'history'"),
            );
        }
        plan_document_library_override(path, &params.edit).and_then(to_json)
    } else {
        apply_document_library_override(path, &params.edit, params.history).and_then(to_json)
    };
    match result {
        Ok(value) => JsonRpcResponse::success(request.id.clone(), value),
        Err(err) => JsonRpcResponse::error(
            request.id.clone(),
            JsonRpcError::application_error(err.to_string()),
        ),
    }
}

fn handle_explain_document(request: &JsonRpcRequest) -> JsonRpcResponse {
    let params = match serde_json::from_value::<DocumentPathParams>(request.params.clone()) {
        Ok(params) => params,
        Err(err) => {
            return JsonRpcResponse::error(
                request.id.clone(),
                JsonRpcError::invalid_params(err.to_string()),
            );
        }
    };
    match read_ocad(&params.path) {
        Ok(doc) => {
            let explain_params = ExplainParams {
                parameters: doc.parameters,
                feature_nodes: doc.feature_nodes,
                feature_graph: Some(doc.feature_graph),
                sketch_count: Some(doc.sketches.len()),
                document_name: Some(doc.metadata.name.clone()),
            };
            match AgentApi.explain(explain_params) {
                Ok(result) => match serde_json::to_value(result) {
                    Ok(value) => JsonRpcResponse::success(request.id.clone(), value),
                    Err(err) => JsonRpcResponse::error(
                        request.id.clone(),
                        JsonRpcError::application_error(err.to_string()),
                    ),
                },
                Err(err) => JsonRpcResponse::error(
                    request.id.clone(),
                    JsonRpcError::application_error(err.to_string()),
                ),
            }
        }
        Err(err) => JsonRpcResponse::error(
            request.id.clone(),
            JsonRpcError::application_error(err.to_string()),
        ),
    }
}

/// Thin transport adapter; Tauri invokes these same desktop backend helpers.
fn handle_feature_editor(request: &JsonRpcRequest) -> JsonRpcResponse {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Params {
        path: String,
        revision: Option<String>,
        edit: Option<opencad_desktop::FeatureEdit>,
        history: Option<opencad_file::DocumentHistory>,
    }
    let result = (|| -> opencad_core::Result<serde_json::Value> {
        let p: Params = serde_json::from_value(request.params.clone())?;
        if request.method == "opencad.list_features" {
            return Ok(serde_json::to_value(
                opencad_desktop::list_document_features(&p.path)?,
            )?);
        }
        let revision = p
            .revision
            .ok_or_else(|| opencad_core::OpenCadError::validation("revision is required"))?;
        let edit = p
            .edit
            .ok_or_else(|| opencad_core::OpenCadError::validation("edit is required"))?;
        if request.method == "opencad.plan_feature_edit" {
            Ok(serde_json::to_value(
                opencad_desktop::plan_document_feature_edit(&p.path, &revision, edit)?,
            )?)
        } else {
            Ok(serde_json::to_value(
                opencad_desktop::apply_document_feature_edit(&p.path, &revision, edit, p.history)?,
            )?)
        }
    })();
    match result {
        Ok(value) => JsonRpcResponse::success(request.id.clone(), value),
        Err(error) => JsonRpcResponse::error(
            request.id.clone(),
            JsonRpcError::application_error(error.to_string()),
        ),
    }
}

fn handle_selection_editor(request: &JsonRpcRequest) -> JsonRpcResponse {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Params {
        path: String,
        edit: opencad_desktop::selection::SelectionEdit,
        history: Option<opencad_file::DocumentHistory>,
    }
    let result = (|| -> opencad_core::Result<Value> {
        let p: Params = serde_json::from_value(request.params.clone())?;
        if request.method == "opencad.plan_selection_edit" {
            Ok(serde_json::to_value(
                opencad_desktop::selection::plan_document_selection_edit(&p.path, &p.edit)?,
            )?)
        } else {
            Ok(serde_json::to_value(
                opencad_desktop::selection::apply_document_selection_edit(
                    &p.path, &p.edit, p.history,
                )?,
            )?)
        }
    })();
    match result {
        Ok(value) => JsonRpcResponse::success(request.id.clone(), value),
        Err(error) => JsonRpcResponse::error(
            request.id.clone(),
            JsonRpcError::application_error(error.to_string()),
        ),
    }
}

fn handle_inspect_selection_frame(request: &JsonRpcRequest) -> JsonRpcResponse {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Params {
        path: String,
    }
    let result = (|| -> opencad_core::Result<Value> {
        let p: Params = serde_json::from_value(request.params.clone())?;
        let frame = opencad_desktop::load_view_data(&p.path)?
            .selection_frame
            .ok_or_else(|| {
                opencad_core::OpenCadError::validation("selection editing requires a part scene")
            })?;
        Ok(serde_json::to_value(frame)?)
    })();
    match result {
        Ok(value) => JsonRpcResponse::success(request.id.clone(), value),
        Err(error) => JsonRpcResponse::error(
            request.id.clone(),
            JsonRpcError::application_error(error.to_string()),
        ),
    }
}

fn handle_hole_creation(request: &JsonRpcRequest) -> JsonRpcResponse {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Params {
        path: String,
        create: Option<opencad_desktop::hole_creation::HoleCreate>,
        history: Option<opencad_file::DocumentHistory>,
    }
    let result = (|| -> opencad_core::Result<Value> {
        use opencad_desktop::hole_creation::*;
        let p: Params = serde_json::from_value(request.params.clone())?;
        if request.method == "opencad.inspect_hole_creation" {
            return Ok(serde_json::to_value(inspect_document_hole_creation(
                &p.path,
            )?)?);
        }
        let create = p
            .create
            .ok_or_else(|| opencad_core::OpenCadError::validation("create is required"))?;
        if request.method == "opencad.plan_hole_create" {
            Ok(serde_json::to_value(plan_document_hole_create(
                &p.path, &create,
            )?)?)
        } else {
            Ok(serde_json::to_value(apply_document_hole_create(
                &p.path, &create, p.history,
            )?)?)
        }
    })();
    match result {
        Ok(value) => JsonRpcResponse::success(request.id.clone(), value),
        Err(error) => JsonRpcResponse::error(
            request.id.clone(),
            JsonRpcError::application_error(error.to_string()),
        ),
    }
}

fn handle_revolve_creation(request: &JsonRpcRequest) -> JsonRpcResponse {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Params {
        path: String,
        create: Option<opencad_desktop::revolve_creation::RevolveCreate>,
        history: Option<opencad_file::DocumentHistory>,
    }
    let result = (|| -> opencad_core::Result<Value> {
        use opencad_desktop::revolve_creation::*;
        let p: Params = serde_json::from_value(request.params.clone())?;
        if request.method == "opencad.inspect_revolve_creation" {
            return Ok(serde_json::to_value(inspect_document_revolve_creation(
                &p.path,
            )?)?);
        }
        let create = p
            .create
            .ok_or_else(|| opencad_core::OpenCadError::validation("create is required"))?;
        if request.method == "opencad.plan_revolve_create" {
            Ok(serde_json::to_value(plan_document_revolve_create(
                &p.path, &create,
            )?)?)
        } else {
            Ok(serde_json::to_value(apply_document_revolve_create(
                &p.path, &create, p.history,
            )?)?)
        }
    })();
    match result {
        Ok(value) => JsonRpcResponse::success(request.id.clone(), value),
        Err(error) => JsonRpcResponse::error(
            request.id.clone(),
            JsonRpcError::application_error(error.to_string()),
        ),
    }
}

fn handle_fillet_creation(request: &JsonRpcRequest) -> JsonRpcResponse {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Params {
        path: String,
        create: Option<opencad_desktop::fillet_creation::FilletCreate>,
        history: Option<opencad_file::DocumentHistory>,
    }
    let result = (|| -> opencad_core::Result<Value> {
        use opencad_desktop::fillet_creation::*;
        let p: Params = serde_json::from_value(request.params.clone())?;
        if request.method == "opencad.inspect_fillet_creation" {
            return Ok(serde_json::to_value(inspect_document_fillet_creation(
                &p.path,
            )?)?);
        }
        let create = p
            .create
            .ok_or_else(|| opencad_core::OpenCadError::validation("create is required"))?;
        if request.method == "opencad.plan_fillet_create" {
            Ok(serde_json::to_value(plan_document_fillet_create(
                &p.path, &create,
            )?)?)
        } else {
            Ok(serde_json::to_value(apply_document_fillet_create(
                &p.path, &create, p.history,
            )?)?)
        }
    })();
    match result {
        Ok(value) => JsonRpcResponse::success(request.id.clone(), value),
        Err(error) => JsonRpcResponse::error(
            request.id.clone(),
            JsonRpcError::application_error(error.to_string()),
        ),
    }
}

fn handle_chamfer_creation(request: &JsonRpcRequest) -> JsonRpcResponse {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Params {
        path: String,
        create: Option<opencad_desktop::chamfer_creation::ChamferCreate>,
        history: Option<opencad_file::DocumentHistory>,
    }
    let result = (|| -> opencad_core::Result<Value> {
        use opencad_desktop::chamfer_creation::*;
        let p: Params = serde_json::from_value(request.params.clone())?;
        if request.method == "opencad.inspect_chamfer_creation" {
            return Ok(serde_json::to_value(inspect_document_chamfer_creation(
                &p.path,
            )?)?);
        }
        let create = p
            .create
            .ok_or_else(|| opencad_core::OpenCadError::validation("create is required"))?;
        if request.method == "opencad.plan_chamfer_create" {
            Ok(serde_json::to_value(plan_document_chamfer_create(
                &p.path, &create,
            )?)?)
        } else {
            Ok(serde_json::to_value(apply_document_chamfer_create(
                &p.path, &create, p.history,
            )?)?)
        }
    })();
    match result {
        Ok(value) => JsonRpcResponse::success(request.id.clone(), value),
        Err(error) => JsonRpcResponse::error(
            request.id.clone(),
            JsonRpcError::application_error(error.to_string()),
        ),
    }
}

fn handle_shell_creation(request: &JsonRpcRequest) -> JsonRpcResponse {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Params {
        path: String,
        create: Option<opencad_desktop::shell_creation::ShellCreate>,
        history: Option<opencad_file::DocumentHistory>,
    }
    let result = (|| -> opencad_core::Result<Value> {
        use opencad_desktop::shell_creation::*;
        let p: Params = serde_json::from_value(request.params.clone())?;
        if request.method == "opencad.inspect_shell_creation" {
            return Ok(serde_json::to_value(inspect_document_shell_creation(
                &p.path,
            )?)?);
        }
        let create = p
            .create
            .ok_or_else(|| opencad_core::OpenCadError::validation("create is required"))?;
        if request.method == "opencad.plan_shell_create" {
            Ok(serde_json::to_value(plan_document_shell_create(
                &p.path, &create,
            )?)?)
        } else {
            Ok(serde_json::to_value(apply_document_shell_create(
                &p.path, &create, p.history,
            )?)?)
        }
    })();
    match result {
        Ok(value) => JsonRpcResponse::success(request.id.clone(), value),
        Err(error) => JsonRpcResponse::error(
            request.id.clone(),
            JsonRpcError::application_error(error.to_string()),
        ),
    }
}

fn handle_proposal(request: &JsonRpcRequest) -> JsonRpcResponse {
    use opencad_desktop::proposal::*;
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Params<T> {
        path: String,
        request: T,
        history: Option<opencad_file::DocumentHistory>,
    }
    let result = (|| -> opencad_core::Result<Value> {
        if request.method == "opencad.review_proposal" {
            let p: Params<ProposalRequest> = serde_json::from_value(request.params.clone())?;
            let review = review_document_proposal(&p.path, &p.request)?;
            return Ok(serde_json::to_value(review)?);
        }
        let p: Params<ProposalApply> = serde_json::from_value(request.params.clone())?;
        let result = apply_document_proposal(&p.path, &p.request, p.history)?;
        Ok(serde_json::to_value(result)?)
    })();
    match result {
        Ok(value) => JsonRpcResponse::success(request.id.clone(), value),
        Err(error) => JsonRpcResponse::error(
            request.id.clone(),
            JsonRpcError::application_error(error.to_string()),
        ),
    }
}

fn handle_condition_edit(request: &JsonRpcRequest) -> JsonRpcResponse {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Params {
        path: String,
        request: opencad_desktop::conditions::ConditionRequest,
        history: Option<opencad_file::DocumentHistory>,
    }
    let result = (|| -> opencad_core::Result<Value> {
        use opencad_desktop::conditions::*;
        let p: Params = serde_json::from_value(request.params.clone())?;
        if request.method == "opencad.plan_condition_edit" {
            let plan = plan_document_condition_edit(&p.path, &p.request)?;
            return Ok(serde_json::to_value(plan)?);
        }
        let result = apply_document_condition_edit(&p.path, &p.request, p.history)?;
        Ok(serde_json::to_value(result)?)
    })();
    match result {
        Ok(value) => JsonRpcResponse::success(request.id.clone(), value),
        Err(error) => JsonRpcResponse::error(
            request.id.clone(),
            JsonRpcError::application_error(error.to_string()),
        ),
    }
}

fn handle_document_versions(request: &JsonRpcRequest) -> JsonRpcResponse {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Params {
        path: String,
        revision: Option<String>,
    }
    let result = (|| -> opencad_core::Result<Value> {
        use opencad_desktop::{git_versions, version_compare};
        let p: Params = serde_json::from_value(request.params.clone())?;
        if request.method == "opencad.list_document_versions" {
            let versions = git_versions::list_document_versions(&p.path)?;
            return Ok(serde_json::to_value(versions)?);
        }
        let revision = p
            .revision
            .ok_or_else(|| opencad_core::OpenCadError::validation("revision is required"))?;
        let comparison = version_compare::compare_document_version(&p.path, &revision)?;
        Ok(serde_json::to_value(comparison)?)
    })();
    match result {
        Ok(value) => JsonRpcResponse::success(request.id.clone(), value),
        Err(error) => JsonRpcResponse::error(
            request.id.clone(),
            JsonRpcError::application_error(error.to_string()),
        ),
    }
}

fn handle_creation_forms(request: &JsonRpcRequest) -> JsonRpcResponse {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Params {
        path: String,
    }
    let result = (|| -> opencad_core::Result<Value> {
        let p: Params = serde_json::from_value(request.params.clone())?;
        let forms = opencad_desktop::creation_forms::inspect_document_creation_forms(&p.path)?;
        Ok(serde_json::to_value(forms)?)
    })();
    match result {
        Ok(value) => JsonRpcResponse::success(request.id.clone(), value),
        Err(error) => JsonRpcResponse::error(
            request.id.clone(),
            JsonRpcError::application_error(error.to_string()),
        ),
    }
}

fn handle_pattern_creation(request: &JsonRpcRequest) -> JsonRpcResponse {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Params {
        path: String,
        create: Option<opencad_desktop::pattern_creation::PatternCreate>,
        history: Option<opencad_file::DocumentHistory>,
    }
    let result = (|| -> opencad_core::Result<Value> {
        use opencad_desktop::pattern_creation::*;
        let p: Params = serde_json::from_value(request.params.clone())?;
        if request.method == "opencad.inspect_pattern_creation" {
            return Ok(serde_json::to_value(inspect_document_pattern_creation(
                &p.path,
            )?)?);
        }
        let create = p
            .create
            .ok_or_else(|| opencad_core::OpenCadError::validation("create is required"))?;
        if request.method == "opencad.plan_pattern_create" {
            Ok(serde_json::to_value(plan_document_pattern_create(
                &p.path, &create,
            )?)?)
        } else {
            Ok(serde_json::to_value(apply_document_pattern_create(
                &p.path, &create, p.history,
            )?)?)
        }
    })();
    match result {
        Ok(value) => JsonRpcResponse::success(request.id.clone(), value),
        Err(error) => JsonRpcResponse::error(
            request.id.clone(),
            JsonRpcError::application_error(error.to_string()),
        ),
    }
}

fn handle_loft_creation(request: &JsonRpcRequest) -> JsonRpcResponse {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Params {
        path: String,
        create: Option<opencad_desktop::loft_creation::LoftCreate>,
        history: Option<opencad_file::DocumentHistory>,
    }
    let result = (|| -> opencad_core::Result<Value> {
        use opencad_desktop::loft_creation::*;
        let p: Params = serde_json::from_value(request.params.clone())?;
        if request.method == "opencad.inspect_loft_creation" {
            return Ok(serde_json::to_value(inspect_document_loft_creation(
                &p.path,
            )?)?);
        }
        let create = p
            .create
            .ok_or_else(|| opencad_core::OpenCadError::validation("create is required"))?;
        if request.method == "opencad.plan_loft_create" {
            Ok(serde_json::to_value(plan_document_loft_create(
                &p.path, &create,
            )?)?)
        } else {
            Ok(serde_json::to_value(apply_document_loft_create(
                &p.path, &create, p.history,
            )?)?)
        }
    })();
    match result {
        Ok(value) => JsonRpcResponse::success(request.id.clone(), value),
        Err(error) => JsonRpcResponse::error(
            request.id.clone(),
            JsonRpcError::application_error(error.to_string()),
        ),
    }
}

fn handle_sweep_creation(request: &JsonRpcRequest) -> JsonRpcResponse {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Params {
        path: String,
        create: Option<opencad_desktop::sweep_creation::SweepCreate>,
        history: Option<opencad_file::DocumentHistory>,
    }
    let result = (|| -> opencad_core::Result<Value> {
        use opencad_desktop::sweep_creation::*;
        let p: Params = serde_json::from_value(request.params.clone())?;
        if request.method == "opencad.inspect_sweep_creation" {
            return Ok(serde_json::to_value(inspect_document_sweep_creation(
                &p.path,
            )?)?);
        }
        let create = p
            .create
            .ok_or_else(|| opencad_core::OpenCadError::validation("create is required"))?;
        if request.method == "opencad.plan_sweep_create" {
            Ok(serde_json::to_value(plan_document_sweep_create(
                &p.path, &create,
            )?)?)
        } else {
            Ok(serde_json::to_value(apply_document_sweep_create(
                &p.path, &create, p.history,
            )?)?)
        }
    })();
    match result {
        Ok(value) => JsonRpcResponse::success(request.id.clone(), value),
        Err(error) => JsonRpcResponse::error(
            request.id.clone(),
            JsonRpcError::application_error(error.to_string()),
        ),
    }
}

fn handle_plane_creation(request: &JsonRpcRequest) -> JsonRpcResponse {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Params {
        path: String,
        create: Option<opencad_desktop::plane_creation::PlaneCreate>,
        history: Option<opencad_file::DocumentHistory>,
    }
    let result = (|| -> opencad_core::Result<Value> {
        use opencad_desktop::plane_creation::*;
        let p: Params = serde_json::from_value(request.params.clone())?;
        if request.method == "opencad.inspect_plane_creation" {
            return Ok(serde_json::to_value(inspect_document_plane_creation(
                &p.path,
            )?)?);
        }
        let create = p
            .create
            .ok_or_else(|| opencad_core::OpenCadError::validation("create is required"))?;
        if request.method == "opencad.plan_plane_create" {
            Ok(serde_json::to_value(plan_document_plane_create(
                &p.path, &create,
            )?)?)
        } else {
            Ok(serde_json::to_value(apply_document_plane_create(
                &p.path, &create, p.history,
            )?)?)
        }
    })();
    match result {
        Ok(value) => JsonRpcResponse::success(request.id.clone(), value),
        Err(error) => JsonRpcResponse::error(
            request.id.clone(),
            JsonRpcError::application_error(error.to_string()),
        ),
    }
}

fn handle_sketch_offset(request: &JsonRpcRequest) -> JsonRpcResponse {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Params {
        path: String,
        offset: opencad_desktop::sketch_offset::SketchOffset,
        history: Option<opencad_file::DocumentHistory>,
    }
    let result = (|| -> opencad_core::Result<Value> {
        use opencad_desktop::sketch_offset::*;
        let p: Params = serde_json::from_value(request.params.clone())?;
        if request.method == "opencad.plan_sketch_offset" {
            Ok(serde_json::to_value(plan_document_sketch_offset(
                &p.path, &p.offset,
            )?)?)
        } else {
            Ok(serde_json::to_value(apply_document_sketch_offset(
                &p.path, &p.offset, p.history,
            )?)?)
        }
    })();
    match result {
        Ok(value) => JsonRpcResponse::success(request.id.clone(), value),
        Err(error) => JsonRpcResponse::error(
            request.id.clone(),
            JsonRpcError::application_error(error.to_string()),
        ),
    }
}

fn handle_sketch_creation(request: &JsonRpcRequest) -> JsonRpcResponse {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Params {
        path: String,
        create: Option<opencad_desktop::sketch_creation::SketchCreate>,
        history: Option<opencad_file::DocumentHistory>,
    }
    let result = (|| -> opencad_core::Result<Value> {
        use opencad_desktop::sketch_creation::*;
        let p: Params = serde_json::from_value(request.params.clone())?;
        if request.method == "opencad.inspect_sketch_creation" {
            return Ok(serde_json::to_value(inspect_document_sketch_creation(
                &p.path,
            )?)?);
        }
        let create = p
            .create
            .ok_or_else(|| opencad_core::OpenCadError::validation("create is required"))?;
        if request.method == "opencad.plan_sketch_create" {
            Ok(serde_json::to_value(plan_document_sketch_create(
                &p.path, &create,
            )?)?)
        } else {
            Ok(serde_json::to_value(apply_document_sketch_create(
                &p.path, &create, p.history,
            )?)?)
        }
    })();
    match result {
        Ok(value) => JsonRpcResponse::success(request.id.clone(), value),
        Err(error) => JsonRpcResponse::error(
            request.id.clone(),
            JsonRpcError::application_error(error.to_string()),
        ),
    }
}

fn handle_sketch_editor(request: &JsonRpcRequest) -> JsonRpcResponse {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Params {
        path: String,
        edit: Option<opencad_desktop::sketch_editor::SketchEdit>,
        query: Option<opencad_desktop::sketch_editor::SketchCurveEditQuery>,
        history: Option<opencad_file::DocumentHistory>,
    }
    let result = (|| -> opencad_core::Result<Value> {
        let p: Params = serde_json::from_value(request.params.clone())?;
        if request.method == "opencad.inspect_sketch_curve_edit" {
            let query = p
                .query
                .ok_or_else(|| opencad_core::OpenCadError::validation("query is required"))?;
            return Ok(serde_json::to_value(
                opencad_desktop::sketch_editor::inspect_document_curve_edit(&p.path, &query)?,
            )?);
        }
        if request.method == "opencad.inspect_sketches" {
            return Ok(serde_json::to_value(
                opencad_desktop::sketch_editor::inspect_document_sketches(&p.path)?,
            )?);
        }
        let edit = p
            .edit
            .ok_or_else(|| opencad_core::OpenCadError::validation("edit is required"))?;
        if request.method == "opencad.plan_sketch_edit" {
            Ok(serde_json::to_value(
                opencad_desktop::sketch_editor::plan_document_sketch_edit(&p.path, &edit)?,
            )?)
        } else {
            Ok(serde_json::to_value(
                opencad_desktop::sketch_editor::apply_document_sketch_edit(
                    &p.path, &edit, p.history,
                )?,
            )?)
        }
    })();
    match result {
        Ok(value) => JsonRpcResponse::success(request.id.clone(), value),
        Err(error) => JsonRpcResponse::error(
            request.id.clone(),
            JsonRpcError::application_error(error.to_string()),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    use opencad_ai::DesignPatch;
    use opencad_core::{DocumentId, DocumentMetadata};
    use opencad_feature::bracket_with_hole;
    use opencad_file::{expanded_dir::serialize_document_files, write_expanded_dir, OcadDocument};
    use opencad_graph::bracket_parameters;
    use tempfile::tempdir;

    fn plugin_fixture(path: &Path) {
        let part = bracket_with_hole().expect("model");
        let metadata = DocumentMetadata::new(
            DocumentId::new("doc:agent-plugin").expect("document"),
            "Agent plugin fixture",
        );
        let mut doc = OcadDocument::from_part_model(metadata, &part);
        doc.parameters = bracket_parameters();
        write_expanded_dir(path, &doc).expect("fixture");
    }

    fn feature_plugin_request(path: &Path, expr: &str) -> JsonRpcRequest {
        JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: serde_json::json!(100),
            method: "opencad.plugin_invoke".into(),
            params: serde_json::json!({
                "plugin_id": "example.bracket-feature",
                "path": path.to_str().expect("path"),
                "request": {
                    "feature_id": "feature:width_edit",
                    "feature_type": "example.bracket-feature",
                    "parameters": {
                        "parameter_id": "param:width",
                        "expr": expr
                    }
                }
            }),
        }
    }

    #[test]
    fn plugin_list_route_is_sorted_and_serializable() {
        let request = JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: serde_json::json!(99),
            method: "opencad.plugin_list".into(),
            params: serde_json::json!({}),
        };
        let response = handle_agent_request(&request);
        assert!(response.error.is_none());
        let result = response.result.expect("result");
        let ids: Vec<_> = result["plugins"]
            .as_array()
            .expect("plugins")
            .iter()
            .map(|plugin| plugin["id"].as_str().expect("id"))
            .collect();
        assert_eq!(
            ids,
            vec![
                "example.bracket-feature",
                "example.json-exporter",
                "example.patch-importer"
            ]
        );
    }

    #[test]
    fn plugin_invoke_route_applies_patch_with_history() {
        let dir = tempdir().expect("tempdir");
        let doc_path = dir.path().join("agent-plugin.ocad.d");
        plugin_fixture(&doc_path);
        let response = handle_agent_request(&feature_plugin_request(&doc_path, "100 mm"));
        assert!(response.error.is_none());
        assert_eq!(response.result.as_ref().expect("result")["applied"], true);
        assert_eq!(
            read_ocad(&doc_path)
                .expect("after")
                .parameters
                .get("param:width")
                .unwrap()
                .expr,
            "100 mm"
        );
    }

    #[test]
    fn plugin_invoke_failure_leaves_document_unchanged() {
        let dir = tempdir().expect("tempdir");
        let doc_path = dir.path().join("agent-plugin.ocad.d");
        plugin_fixture(&doc_path);
        let before = read_ocad(&doc_path).expect("before");
        let before_files = serialize_document_files(&before).expect("before files");
        let response = handle_agent_request(&feature_plugin_request(&doc_path, "not_a_length"));
        assert!(response.error.is_some());
        let after = read_ocad(&doc_path).expect("after");
        assert_eq!(
            serialize_document_files(&after).expect("after files"),
            before_files
        );
    }

    #[test]
    fn plugin_export_route_returns_bytes_and_metadata() {
        let dir = tempdir().expect("tempdir");
        let doc_path = dir.path().join("agent-plugin.ocad.d");
        plugin_fixture(&doc_path);
        let request = JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: serde_json::json!(101),
            method: "opencad.plugin_invoke".into(),
            params: serde_json::json!({
                "plugin_id": "example.json-exporter",
                "path": doc_path.to_str().expect("path"),
                "request": { "format": "json" }
            }),
        };
        let response = handle_agent_request(&request);
        assert!(response.error.is_none());
        let result = response.result.expect("result");
        assert_eq!(result["invocation"]["format"], "json");
        assert_eq!(result["invocation"]["media_type"], "application/json");
        assert!(
            result["invocation"]["data"]
                .as_array()
                .expect("bytes")
                .len()
                > 10
        );
    }

    #[test]
    fn inspect_document_via_json_rpc() {
        let dir = tempdir().expect("tempdir");
        let doc_path = dir.path().join("bracket.ocad.d");
        let part = bracket_with_hole().expect("model");
        let metadata = DocumentMetadata::new(
            DocumentId::new("doc:bracket_001").expect("id"),
            "Bracket with Hole",
        );
        let mut doc = OcadDocument::from_part_model(metadata, &part);
        doc.parameters = bracket_parameters();
        write_expanded_dir(&doc_path, &doc).expect("write");

        let request = JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: serde_json::json!(1),
            method: "opencad.inspect".into(),
            params: serde_json::json!({ "path": doc_path.to_str().expect("path") }),
        };
        let response = handle_agent_request(&request);
        assert!(response.error.is_none());
        assert_eq!(response.result.expect("result")["features"], 4);
    }

    #[test]
    fn patch_apply_document_via_json_rpc() {
        let dir = tempdir().expect("tempdir");
        let doc_path = dir.path().join("bracket.ocad.d");
        let part = bracket_with_hole().expect("model");
        let metadata = DocumentMetadata::new(
            DocumentId::new("doc:bracket_001").expect("id"),
            "Bracket with Hole",
        );
        let mut doc = OcadDocument::from_part_model(metadata, &part);
        doc.parameters = bracket_parameters();
        write_expanded_dir(&doc_path, &doc).expect("write");

        let request = JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: serde_json::json!(2),
            method: "opencad.patch_apply_document".into(),
            params: serde_json::json!({
                "path": doc_path.to_str().expect("path"),
                "patch": DesignPatch::set_parameter("param:width", "100 mm"),
            }),
        };
        let response = handle_agent_request(&request);
        assert!(response.error.is_none());
        let restored = read_ocad(&doc_path).expect("read");
        let values = opencad_graph::evaluate_param_graph(&restored.parameters).expect("eval");
        assert!((values["width"] - 0.1).abs() < 1e-9);
    }

    /// Bearing carrier copied to a temp dir; `bore_diameter` starts at 18 mm.
    fn bearing_carrier_copy(dir: &Path) -> String {
        let source = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../examples/bearing_carrier.ocad.d"
        );
        let doc = read_ocad(source).expect("read example");
        let path = dir.join("bearing_carrier.ocad.d");
        write_expanded_dir(&path, &doc).expect("write copy");
        path.to_str().expect("path").to_string()
    }

    fn bore_patch(expr: &str, expected_effects: serde_json::Value) -> serde_json::Value {
        serde_json::json!({
            "intent": format!("Set the bearing bore to {expr}"),
            "operations": [{ "type": "set_parameter", "id": "param:bore_diameter", "expr": expr }],
            "expected_effects": expected_effects,
        })
    }

    fn patch_request(method: &str, params: serde_json::Value) -> JsonRpcRequest {
        JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: serde_json::json!(7),
            method: method.into(),
            params,
        }
    }

    fn bore_expr(path: &str) -> String {
        read_ocad(path)
            .expect("read")
            .parameters
            .get("param:bore_diameter")
            .expect("bore parameter")
            .expr
            .clone()
    }

    #[test]
    fn dry_run_document_reports_the_feature_that_fails_to_regenerate() {
        let dir = tempdir().expect("tempdir");
        let path = bearing_carrier_copy(dir.path());
        let response = handle_agent_request(&patch_request(
            "opencad.patch_dry_run_document",
            serde_json::json!({ "path": path, "patch": bore_patch("200 mm", serde_json::json!([])) }),
        ));
        let result = response.result.expect("dry-run result");
        let verification = &result["verification"];
        assert_eq!(verification["passed"], false);
        let error = verification["error"].as_str().expect("error");
        assert!(error.contains("feature 'feature:bearing_bore'"), "{error}");
        assert_eq!(bore_expr(&path), "18 mm");
    }

    #[test]
    fn apply_document_rejects_a_patch_that_does_not_regenerate() {
        let dir = tempdir().expect("tempdir");
        let path = bearing_carrier_copy(dir.path());
        let response = handle_agent_request(&patch_request(
            "opencad.patch_apply_document",
            serde_json::json!({ "path": path, "patch": bore_patch("200 mm", serde_json::json!([])) }),
        ));
        let message = response.error.expect("rejected").message;
        assert!(message.contains("document was not changed"), "{message}");
        assert!(message.contains("feature:bearing_bore"), "{message}");
        assert_eq!(bore_expr(&path), "18 mm");
    }

    /// ADR-126: an unsound sweep is refused, and a file that already holds one
    /// can still be read and repaired.
    #[test]
    fn unsound_sweeps_are_refused_and_existing_ones_can_be_repaired() {
        let dir = tempdir().expect("tempdir");
        let source = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../examples/native_sweep_sketches.ocad.d"
        );
        let mut doc = read_ocad(source).expect("read");
        let path = dir.path().join("sweep.ocad.d");
        write_expanded_dir(&path, &doc).expect("write");
        let file = path.to_string_lossy().into_owned();
        let sweep = |along: &str| {
            serde_json::json!({
                "intent": "Sweep a pipe",
                "operations": [{ "type": "add_feature", "position": { "at": "end" }, "node": {
                    "id": "feature:tube", "name": "Tube",
                    "definition": {
                        "type": "sweep", "sketch_feature": "feature:pipe",
                        "profile_ref": "sketch:pipe/profile:outer",
                        "path_sketch_feature": along, "operation": "new_body"
                    }
                }}]
            })
        };
        let apply = |patch: serde_json::Value| {
            handle_agent_request(&patch_request(
                "opencad.patch_apply_document",
                serde_json::json!({ "path": file, "patch": patch }),
            ))
        };
        let message = apply(sweep("feature:corner")).error.expect("sharp").message;
        assert!(message.contains("sharp corner"), "{message}");
        assert!(message.contains("document was not changed"), "{message}");
        assert_eq!(
            read_ocad(&path).expect("read").feature_graph,
            doc.feature_graph
        );

        // Written by an earlier version: the bend is tighter than the pipe.
        for patch in [
            sweep("feature:path"),
            serde_json::json!({ "intent": "Tighten", "operations": [
                { "type": "set_parameter", "id": "param:bend_radius", "expr": "4 mm" }
            ]}),
        ] {
            let patch = serde_json::from_value(patch).expect("patch");
            opencad_file::apply_patch_to_document(&mut doc, &patch).expect("author");
        }
        write_expanded_dir(&path, &doc).expect("write");
        let inspect = || {
            handle_agent_request(&patch_request(
                "opencad.inspect_regeneration_document",
                serde_json::json!({ "path": file }),
            ))
        };
        let report = serde_json::to_string(&inspect()).expect("json");
        assert!(report.contains("too tight"), "{report}");
        let repaired = apply(serde_json::json!({ "intent": "Widen", "operations": [
            { "type": "set_parameter", "id": "param:bend_radius", "expr": "20 mm" }
        ]}));
        assert!(repaired.error.is_none(), "{:?}", repaired.error);
        assert_eq!(inspect().result.expect("report")["status"], "regenerated");
    }

    /// ADR-127: the published example draws a path that a sweep can follow.
    #[test]
    fn the_joined_path_example_is_offered_for_a_sweep() {
        let dir = tempdir().expect("tempdir");
        let examples = concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples");
        let doc = read_ocad(format!("{examples}/native_sweep_sketches.ocad.d")).expect("read");
        let path = dir.path().join("path.ocad.d");
        write_expanded_dir(&path, &doc).expect("write");
        let file = path.to_string_lossy().into_owned();
        let call = |method: &str, extra: serde_json::Value| {
            let mut params = extra;
            params["path"] = file.clone().into();
            let response = handle_agent_request(&patch_request(method, params));
            assert!(response.error.is_none(), "{method}: {:?}", response.error);
            response.result.expect("result")
        };
        let state = call("opencad.inspect_sketch_creation", serde_json::json!({}));
        let sketch = state["suggested_sketch_id"].clone();
        let owner = state["suggested_feature_id"].clone();
        call(
            "opencad.apply_sketch_create",
            serde_json::json!({ "create": {
                "document_id": state["document_id"], "revision": state["revision"],
                "sketch_id": sketch, "feature_id": owner, "name": "Drawn path", "plane": "XZ"
            }}),
        );
        let example = std::fs::read_to_string(format!("{examples}/agent/draw_joined_path.json"));
        let example: serde_json::Value =
            serde_json::from_str(&example.expect("example")).expect("json");
        for operations in example["batches"].as_array().expect("batches") {
            let state = call("opencad.inspect_sketches", serde_json::json!({}));
            call(
                "opencad.apply_sketch_edit",
                serde_json::json!({ "edit": {
                    "document_id": state["document_id"], "revision": state["revision"],
                    "sketch_id": sketch, "operations": operations
                }}),
            );
        }
        let sweeps = call("opencad.inspect_sweep_creation", serde_json::json!({}));
        let choices = sweeps["choices"].as_array().expect("choices");
        let choice = choices
            .iter()
            .find(|c| c["path_sketch_feature"] == owner && c["sketch_feature"] == "feature:pipe")
            .expect("drawn path");
        let length = choice["length_m"].as_f64().expect("length");
        assert!((length - (0.055 + 0.01 * std::f64::consts::PI)).abs() < 1e-9);
    }

    #[test]
    fn apply_document_rejects_an_unmet_expected_effect() {
        let dir = tempdir().expect("tempdir");
        let path = bearing_carrier_copy(dir.path());
        // A smaller bore adds material, so a mass decrease cannot hold.
        let effects = serde_json::json!([{ "type": "mass_delta_kg", "min": -1.0, "max": 0.0 }]);
        let response = handle_agent_request(&patch_request(
            "opencad.patch_apply_document",
            serde_json::json!({ "path": path, "patch": bore_patch("8 mm", effects) }),
        ));
        let message = response.error.expect("rejected").message;
        assert!(message.contains("expected effect not met"), "{message}");
        assert_eq!(bore_expr(&path), "18 mm");
    }

    /// The two-bracket assembly guarded by the checked-in clearance
    /// assertion patch (MCAD-P10-001).
    fn guarded_bracket_assembly_copy(dir: &Path) -> String {
        let examples = concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples");
        let source = format!("{examples}/assembly_two_brackets.ocad.d");
        let part = read_ocad(format!("{source}/parts/bracket.ocad.d")).expect("read part");
        let doc = read_ocad(&source).expect("read assembly");
        let path = dir.join("assembly_two_brackets.ocad.d");
        write_expanded_dir(&path, &doc).expect("write assembly");
        write_expanded_dir(path.join("parts/bracket.ocad.d"), &part).expect("write part");
        let path = path.to_str().expect("path").to_string();

        let guard: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(format!(
                "{examples}/agent/assembly_clearance_assertion_patch.json"
            ))
            .expect("read guard patch"),
        )
        .expect("guard patch json");
        let response = handle_agent_request(&patch_request(
            "opencad.patch_apply_document",
            serde_json::json!({ "path": path, "patch": guard }),
        ));
        let result = response.result.expect("guard applied");
        let ids: Vec<_> = result["verification"]["assertions"]
            .as_array()
            .expect("assertions")
            .iter()
            .map(|item| (item["id"].clone(), item["passed"].clone()))
            .collect();
        assert_eq!(
            ids,
            [
                (
                    serde_json::json!("assertion:bodies"),
                    serde_json::json!(true)
                ),
                (
                    serde_json::json!("assertion:clearance"),
                    serde_json::json!(true)
                ),
            ]
        );
        path
    }

    fn spacing_m(path: &str) -> f64 {
        let doc = read_ocad(path).expect("read");
        let assembly = doc.assembly.expect("assembly");
        let mate = assembly
            .mates
            .iter()
            .find(|mate| mate.id.as_str() == "mate:spacing")
            .expect("spacing mate");
        match mate.kind {
            opencad_assembly::MateKind::Distance { distance_m, .. } => distance_m,
            _ => panic!("spacing is a distance mate"),
        }
    }

    fn spacing_patch(distance_m: f64) -> serde_json::Value {
        serde_json::json!({
            "intent": format!("Space the brackets {distance_m} m apart"),
            "operations": [{ "type": "set_mate_distance", "mate_id": "mate:spacing", "distance_m": distance_m }],
        })
    }

    #[test]
    fn apply_document_refuses_an_assembly_patch_that_violates_an_assertion() {
        let dir = tempdir().expect("tempdir");
        let path = guarded_bracket_assembly_copy(dir.path());

        let response = handle_agent_request(&patch_request(
            "opencad.patch_apply_document",
            serde_json::json!({ "path": path, "patch": spacing_patch(0.01) }),
        ));
        let message = response.error.expect("rejected").message;
        assert!(message.contains("document was not changed"), "{message}");
        assert!(message.contains("assertion:clearance"), "{message}");
        assert!(message.contains("interference count 1"), "{message}");
        assert!((spacing_m(&path) - 0.12).abs() < 1e-12);

        let response = handle_agent_request(&patch_request(
            "opencad.patch_apply_document",
            serde_json::json!({ "path": path, "patch": spacing_patch(0.15) }),
        ));
        let result = response.result.expect("applied");
        let assertions = &result["verification"]["assertions"];
        assert_eq!(assertions[1]["id"], "assertion:clearance");
        assert_eq!(assertions[1]["passed"], true);
        assert!((spacing_m(&path) - 0.15).abs() < 1e-12);
    }

    #[test]
    fn apply_document_writes_a_verified_patch_and_returns_its_evidence() {
        let dir = tempdir().expect("tempdir");
        let path = bearing_carrier_copy(dir.path());
        let effects = serde_json::json!([{ "type": "mass_delta_kg", "min": 0.0, "max": 1.0 }]);
        let response = handle_agent_request(&patch_request(
            "opencad.patch_apply_document",
            serde_json::json!({ "path": path, "patch": bore_patch("8 mm", effects) }),
        ));
        let result = response.result.expect("applied");
        let verification = &result["verification"];
        assert_eq!(verification["passed"], true);
        assert_eq!(verification["expected_effects"][0]["passed"], true);
        let geometry = &verification["diff"]["geometry"];
        let before = geometry["mass_before"].as_f64().expect("mass before");
        let after = geometry["mass_after"].as_f64().expect("mass after");
        assert!(after > before, "{before} -> {after}");
        assert_eq!(bore_expr(&path), "8 mm");
    }

    #[test]
    fn apply_document_without_verify_skips_the_geometry_gate() {
        let dir = tempdir().expect("tempdir");
        let path = bearing_carrier_copy(dir.path());
        let response = handle_agent_request(&patch_request(
            "opencad.patch_apply_document",
            serde_json::json!({
                "path": path,
                "patch": bore_patch("200 mm", serde_json::json!([])),
                "verify": false,
            }),
        ));
        let result = response.result.expect("applied");
        assert!(result.get("verification").is_none());
        assert_eq!(bore_expr(&path), "200 mm");
    }

    #[test]
    fn apply_document_accepts_a_staged_step_that_has_no_solid_yet() {
        let dir = tempdir().expect("tempdir");
        let path = dir.path().join("plate.ocad.d");
        let metadata = DocumentMetadata::new(DocumentId::new("doc:plate").expect("id"), "Plate");
        write_expanded_dir(&path, &OcadDocument::new(metadata)).expect("write");
        let full: serde_json::Value = serde_json::from_str(include_str!(
            "../../../examples/agent/author_plate_from_empty_patch.json"
        ))
        .expect("example patch");
        // Parameters, both sketches, and the sketch feature, but no extrude.
        let operations = full["operations"].as_array().expect("operations");
        let sketch_feature = operations
            .iter()
            .position(|op| op["node"]["id"] == "feature:sketch_base")
            .expect("sketch feature");
        let staged = serde_json::json!({ "operations": operations[..=sketch_feature] });
        let response = handle_agent_request(&patch_request(
            "opencad.patch_apply_document",
            serde_json::json!({ "path": path.to_str().expect("path"), "patch": staged }),
        ));
        let result = response.result.expect("staged step applied");
        assert_eq!(result["verification"]["passed"], true);
        assert_eq!(result["verification"]["geometry"]["after_triangles"], 0);
    }

    #[test]
    fn verification_accepts_empty_assemblies_and_drawings() {
        let dir = tempdir().expect("tempdir");
        let documents = [
            (
                "assembly.ocad.d",
                DocumentMetadata::new_assembly(DocumentId::new("doc:asm").expect("id"), "A"),
            ),
            (
                "drawing.ocad.d",
                DocumentMetadata::new_drawing(DocumentId::new("doc:drw").expect("id"), "D"),
            ),
        ];
        for (name, metadata) in documents {
            let path = dir.path().join(name);
            write_expanded_dir(&path, &OcadDocument::new(metadata)).expect("write");
            let patch = serde_json::json!({ "operations": [
                { "type": "add_parameter", "id": "param:gap", "name": "gap", "expr": "2 mm" }
            ]});
            let response = handle_agent_request(&patch_request(
                "opencad.patch_apply_document",
                serde_json::json!({ "path": path.to_str().expect("path"), "patch": patch }),
            ));
            let result = response
                .result
                .unwrap_or_else(|| panic!("{name}: {:?}", response.error));
            assert_eq!(result["verification"]["passed"], true, "{name}");
        }
    }

    #[test]
    fn history_undo_and_redo_document_via_json_rpc() {
        let dir = tempdir().expect("tempdir");
        let doc_path = dir.path().join("bracket.ocad.d");
        let part = bracket_with_hole().expect("model");
        let metadata = DocumentMetadata::new(
            DocumentId::new("doc:bracket_001").expect("id"),
            "Bracket with Hole",
        );
        let mut before = OcadDocument::from_part_model(metadata, &part);
        before.parameters = bracket_parameters();
        write_expanded_dir(&doc_path, &before).expect("write before");

        let apply_request = JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: serde_json::json!(2),
            method: "opencad.patch_apply_document".into(),
            params: serde_json::json!({
                "path": doc_path.to_str().expect("path"),
                "patch": DesignPatch::set_parameter("param:width", "100 mm"),
            }),
        };
        let apply_response = handle_agent_request(&apply_request);
        assert!(apply_response.error.is_none());
        let applied_result = apply_response.result.expect("apply result");
        let history: DocumentHistory =
            serde_json::from_value(applied_result["history"].clone()).expect("apply history");
        let after = read_ocad(&doc_path).expect("read after");
        assert_ne!(before, after);

        let undo_request = JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: serde_json::json!(3),
            method: "opencad.history_undo_document".into(),
            params: serde_json::json!({
                "path": doc_path.to_str().expect("path"),
                "history": history,
            }),
        };
        let undo_response = handle_agent_request(&undo_request);
        assert!(undo_response.error.is_none());
        assert_eq!(read_ocad(&doc_path).expect("undo document"), before);
        let undone_history: DocumentHistory =
            serde_json::from_value(undo_response.result.expect("undo result")["history"].clone())
                .expect("undo history");

        let redo_request = JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: serde_json::json!(4),
            method: "opencad.history_redo_document".into(),
            params: serde_json::json!({
                "path": doc_path.to_str().expect("path"),
                "history": undone_history,
            }),
        };
        let redo_response = handle_agent_request(&redo_request);
        assert!(redo_response.error.is_none());
        assert_eq!(read_ocad(&doc_path).expect("redo document"), after);
    }

    #[test]
    fn regen_document_via_json_rpc() {
        let dir = tempdir().expect("tempdir");
        let doc_path = dir.path().join("bracket.ocad.d");
        let part = bracket_with_hole().expect("model");
        let metadata = DocumentMetadata::new(
            DocumentId::new("doc:bracket_001").expect("id"),
            "Bracket with Hole",
        );
        let mut doc = OcadDocument::from_part_model(metadata, &part);
        doc.parameters = bracket_parameters();
        write_expanded_dir(&doc_path, &doc).expect("write");

        let request = JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: serde_json::json!(3),
            method: "opencad.regen_document".into(),
            params: serde_json::json!({ "path": doc_path.to_str().expect("path") }),
        };
        let response = handle_agent_request(&request);
        assert!(response.error.is_none());
        let result = response.result.expect("result");
        assert_eq!(result["regenerated"].as_array().expect("regen").len(), 4);
        assert!(result["volume_m3"].as_f64().expect("volume") > 0.0);
    }

    #[test]
    fn regen_in_memory_via_json_rpc() {
        let part = bracket_with_hole().expect("model");
        let metadata = DocumentMetadata::new(
            DocumentId::new("doc:bracket_001").expect("id"),
            "Bracket with Hole",
        );
        let doc = OcadDocument::from_part_model(metadata, &part);
        let body = RegenBodyParams {
            parameters: bracket_parameters(),
            sketches: doc.sketches,
            feature_graph: doc.feature_graph,
            feature_nodes: doc.feature_nodes,
        };

        let request = JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: serde_json::json!(4),
            method: "opencad.regen".into(),
            params: serde_json::to_value(body).expect("params"),
        };
        let response = handle_agent_request(&request);
        assert!(response.error.is_none());
        let result = response.result.expect("result");
        assert_eq!(result["regenerated"].as_array().expect("regen").len(), 4);
        assert!(result["mass_kg"].as_f64().expect("mass") > 0.0);
    }

    #[test]
    fn export_document_via_json_rpc() {
        let dir = tempdir().expect("tempdir");
        let doc_path = dir.path().join("bracket.ocad.d");
        let part = bracket_with_hole().expect("model");
        let metadata = DocumentMetadata::new(
            DocumentId::new("doc:bracket_001").expect("id"),
            "Bracket with Hole",
        );
        let mut doc = OcadDocument::from_part_model(metadata, &part);
        doc.parameters = bracket_parameters();
        write_expanded_dir(&doc_path, &doc).expect("write");

        let output = dir.path().join("bracket.stl");
        let request = JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: serde_json::json!(5),
            method: "opencad.export".into(),
            params: serde_json::json!({
                "path": doc_path.to_str().expect("path"),
                "output": output.to_str().expect("stl"),
            }),
        };
        let response = handle_agent_request(&request);
        assert!(response.error.is_none(), "{:?}", response.error);
        let result = response.result.expect("result");
        assert_eq!(result["format"], "stl");
        assert!(result["triangles"].as_u64().expect("triangles") > 0);
        assert!(output.is_file());
    }

    #[test]
    fn diff_document_with_patch_via_json_rpc() {
        let dir = tempdir().expect("tempdir");
        let doc_path = dir.path().join("bracket.ocad.d");
        let part = bracket_with_hole().expect("model");
        let metadata = DocumentMetadata::new(
            DocumentId::new("doc:bracket_001").expect("id"),
            "Bracket with Hole",
        );
        let mut doc = OcadDocument::from_part_model(metadata, &part);
        doc.parameters = bracket_parameters();
        write_expanded_dir(&doc_path, &doc).expect("write");

        let request = JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: serde_json::json!(6),
            method: "opencad.diff_document".into(),
            params: serde_json::json!({
                "before": doc_path.to_str().expect("path"),
                "patch": DesignPatch::set_parameter("param:width", "100 mm"),
            }),
        };
        let response = handle_agent_request(&request);
        assert!(response.error.is_none(), "{:?}", response.error);
        let result = response.result.expect("result");
        let changes = result["changes"].as_array().expect("changes");
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0]["kind"], "parameter_changed");
    }

    #[test]
    fn diff_document_two_paths_via_json_rpc() {
        let dir = tempdir().expect("tempdir");
        let before_path = dir.path().join("before.ocad.d");
        let after_path = dir.path().join("after.ocad.d");
        let part = bracket_with_hole().expect("model");
        let metadata = DocumentMetadata::new(
            DocumentId::new("doc:bracket_001").expect("id"),
            "Bracket with Hole",
        );
        let mut before_doc = OcadDocument::from_part_model(metadata.clone(), &part);
        before_doc.parameters = bracket_parameters();
        write_expanded_dir(&before_path, &before_doc).expect("write before");

        let mut after_doc = before_doc.clone();
        apply_patch_to_document(
            &mut after_doc,
            &DesignPatch::set_parameter("param:width", "100 mm"),
        )
        .expect("patch");
        write_expanded_dir(&after_path, &after_doc).expect("write after");

        let request = JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: serde_json::json!(7),
            method: "opencad.diff_document".into(),
            params: serde_json::json!({
                "before": before_path.to_str().expect("before"),
                "after": after_path.to_str().expect("after"),
            }),
        };
        let response = handle_agent_request(&request);
        assert!(response.error.is_none(), "{:?}", response.error);
        let result = response.result.expect("result");
        let changes = result["changes"].as_array().expect("changes");
        assert_eq!(changes.len(), 1);
    }

    #[test]
    fn query_document_via_json_rpc() {
        let dir = tempdir().expect("tempdir");
        let doc_path = dir.path().join("bracket.ocad.d");
        let part = bracket_with_hole().expect("model");
        let metadata = DocumentMetadata::new(
            DocumentId::new("doc:bracket_001").expect("id"),
            "Bracket with Hole",
        );
        let mut doc = OcadDocument::from_part_model(metadata, &part);
        doc.parameters = bracket_parameters();
        write_expanded_dir(&doc_path, &doc).expect("write");

        let request = JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: serde_json::json!(8),
            method: "opencad.query_document".into(),
            params: serde_json::json!({
                "path": doc_path.to_str().expect("path"),
                "query": { "kind": "feature_order" },
            }),
        };
        let response = handle_agent_request(&request);
        assert!(response.error.is_none(), "{:?}", response.error);
        let result = response.result.expect("result");
        assert_eq!(result["kind"], "feature_order");
        assert_eq!(result["order"].as_array().expect("order").len(), 4);
    }

    #[test]
    fn query_document_inspects_parameter_intent() {
        let request = JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: serde_json::json!(8),
            method: "opencad.query_document".into(),
            params: serde_json::json!({
                "path": concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/bracket.ocad.d"),
                "query": { "kind": "inspect_parameter", "id": "param:thickness" },
            }),
        };
        let response = handle_agent_request(&request);
        assert!(response.error.is_none(), "{:?}", response.error);
        let result = response.result.expect("result");
        assert_eq!(result["kind"], "parameter_intent");
        assert_eq!(
            result["item"]["predicted_dirty_features"],
            serde_json::json!(["feature:extrude_base", "feature:hole_mount"])
        );
    }

    #[test]
    fn inspect_regeneration_document_reports_a_regenerating_part() {
        let request = JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: serde_json::json!(9),
            method: "opencad.inspect_regeneration_document".into(),
            params: serde_json::json!({
                "path": concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/bracket.ocad.d"),
            }),
        };
        let response = handle_agent_request(&request);
        assert!(response.error.is_none(), "{:?}", response.error);
        let result = response.result.expect("result");
        assert_eq!(result["status"], "regenerated");
        assert!(result.get("failure").is_none());
        assert!(result["volume_m3"].as_f64().unwrap_or(0.0) > 0.0);
    }

    #[test]
    fn query_document_lists_sketch_constraints() {
        let dir = tempdir().expect("tempdir");
        let doc_path = dir.path().join("bracket.ocad.d");
        let part = bracket_with_hole().expect("model");
        let metadata = DocumentMetadata::new(
            DocumentId::new("doc:bracket_001").expect("id"),
            "Bracket with Hole",
        );
        let mut doc = OcadDocument::from_part_model(metadata, &part);
        doc.parameters = bracket_parameters();
        write_expanded_dir(&doc_path, &doc).expect("write");

        let request = JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: serde_json::json!(10),
            method: "opencad.query_document".into(),
            params: serde_json::json!({
                "path": doc_path.to_str().expect("path"),
                "query": { "kind": "list_sketch_constraints", "sketch_id": "sketch:base" },
            }),
        };
        let response = handle_agent_request(&request);
        assert!(response.error.is_none(), "{:?}", response.error);
        let result = response.result.expect("result");
        assert_eq!(result["kind"], "sketch_constraints");
        assert_eq!(result["sketch_id"], "sketch:base");
        assert_eq!(result["items"].as_array().expect("items").len(), 6);
    }

    #[test]
    fn query_document_returns_feature_dependency_neighbors() {
        let dir = tempdir().expect("tempdir");
        let doc_path = dir.path().join("bracket.ocad.d");
        let part = bracket_with_hole().expect("model");
        let metadata = DocumentMetadata::new(
            DocumentId::new("doc:bracket_001").expect("id"),
            "Bracket with Hole",
        );
        let mut doc = OcadDocument::from_part_model(metadata, &part);
        doc.parameters = bracket_parameters();
        write_expanded_dir(&doc_path, &doc).expect("write");

        let request = JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: serde_json::json!(11),
            method: "opencad.query_document".into(),
            params: serde_json::json!({
                "path": doc_path.to_str().expect("path"),
                "query": { "kind": "get_feature_dependencies", "id": "feature:hole_mount" },
            }),
        };
        let response = handle_agent_request(&request);
        assert!(response.error.is_none(), "{:?}", response.error);
        let result = response.result.expect("result");
        let upstream = result["item"]["upstream"].as_array().expect("upstream");
        assert!(upstream
            .iter()
            .any(|value| value.as_str() == Some("feature:extrude_base")));
    }

    #[test]
    fn query_document_lists_sketch_entities() {
        let dir = tempdir().expect("tempdir");
        let doc_path = dir.path().join("bracket.ocad.d");
        let part = bracket_with_hole().expect("model");
        let metadata = DocumentMetadata::new(
            DocumentId::new("doc:bracket_001").expect("id"),
            "Bracket with Hole",
        );
        let mut doc = OcadDocument::from_part_model(metadata, &part);
        doc.parameters = bracket_parameters();
        write_expanded_dir(&doc_path, &doc).expect("write");

        let request = JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: serde_json::json!(12),
            method: "opencad.query_document".into(),
            params: serde_json::json!({
                "path": doc_path.to_str().expect("path"),
                "query": { "kind": "list_sketch_entities", "sketch_id": "sketch:hole" },
            }),
        };
        let response = handle_agent_request(&request);
        assert!(response.error.is_none(), "{:?}", response.error);
        let result = response.result.expect("result");
        assert_eq!(result["kind"], "sketch_entities");
        assert_eq!(result["items"].as_array().expect("items").len(), 2);
    }

    #[test]
    fn pick_document_via_json_rpc() {
        let dir = tempdir().expect("tempdir");
        let doc_path = dir.path().join("bracket.ocad.d");
        let part = bracket_with_hole().expect("model");
        let metadata = DocumentMetadata::new(
            DocumentId::new("doc:bracket_001").expect("id"),
            "Bracket with Hole",
        );
        let mut doc = OcadDocument::from_part_model(metadata, &part);
        doc.parameters = bracket_parameters();
        write_expanded_dir(&doc_path, &doc).expect("write");

        let request = JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: serde_json::json!(13),
            method: "opencad.pick_document".into(),
            params: serde_json::json!({
                "path": doc_path.to_str().expect("path"),
                "x": 256.0,
                "y": 256.0,
            }),
        };
        let response = handle_agent_request(&request);
        assert!(response.error.is_none(), "{:?}", response.error);
        let result = response.result.expect("result");
        assert_eq!(result["width"], 512);
        assert!(result["triangle_count"].as_u64().expect("triangles") > 0);
        assert!(result["overlay_line_count"].as_u64().expect("lines") > 0);
        let kind = result["selection"]["kind"].as_str().expect("kind");
        assert!(
            kind == "solid_triangle" || kind == "sketch_line" || kind == "none",
            "unexpected kind: {kind}"
        );
    }

    #[test]
    fn query_document_lists_overlay_lines() {
        let dir = tempdir().expect("tempdir");
        let doc_path = dir.path().join("bracket.ocad.d");
        let part = bracket_with_hole().expect("model");
        let metadata = DocumentMetadata::new(
            DocumentId::new("doc:bracket_001").expect("id"),
            "Bracket with Hole",
        );
        let mut doc = OcadDocument::from_part_model(metadata, &part);
        doc.parameters = bracket_parameters();
        write_expanded_dir(&doc_path, &doc).expect("write");

        let request = JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: serde_json::json!(14),
            method: "opencad.query_document".into(),
            params: serde_json::json!({
                "path": doc_path.to_str().expect("path"),
                "query": { "kind": "list_overlay_lines" },
            }),
        };
        let response = handle_agent_request(&request);
        assert!(response.error.is_none(), "{:?}", response.error);
        let result = response.result.expect("result");
        assert_eq!(result["kind"], "overlay_lines");
        let items = result["items"].as_array().expect("items");
        assert!(!items.is_empty());
        assert!(items
            .iter()
            .any(|item| item["entity_id"].as_str().is_some()));
    }

    #[test]
    fn query_document_lists_face_groups() {
        let dir = tempdir().expect("tempdir");
        let doc_path = dir.path().join("bracket.ocad.d");
        let part = bracket_with_hole().expect("model");
        let metadata = DocumentMetadata::new(
            DocumentId::new("doc:bracket_001").expect("id"),
            "Bracket with Hole",
        );
        let mut doc = OcadDocument::from_part_model(metadata, &part);
        doc.parameters = bracket_parameters();
        write_expanded_dir(&doc_path, &doc).expect("write");

        let request = JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: serde_json::json!(15),
            method: "opencad.query_document".into(),
            params: serde_json::json!({
                "path": doc_path.to_str().expect("path"),
                "query": { "kind": "list_face_groups" },
            }),
        };
        let response = handle_agent_request(&request);
        assert!(response.error.is_none(), "{:?}", response.error);
        let result = response.result.expect("result");
        assert_eq!(result["kind"], "face_groups");
        let items = result["items"].as_array().expect("items");
        assert!(!items.is_empty());
        assert!(items
            .iter()
            .any(|item| item["face_role"].as_str() == Some("top")));
    }

    #[test]
    fn query_document_lists_assembly_instances() {
        use opencad_assembly::{AssemblyModel, Component, Instance, Placement};
        use opencad_core::{ComponentId, InstanceId};

        let dir = tempdir().expect("tempdir");
        let doc_path = dir.path().join("assembly.ocad.d");
        let doc = OcadDocument {
            metadata: DocumentMetadata::new_assembly(
                DocumentId::new("doc:assembly_test").expect("id"),
                "Test Assembly",
            ),
            parameters: bracket_parameters(),
            sketches: Vec::new(),
            feature_graph: opencad_graph::FeatureGraph::new(),
            feature_nodes: Vec::new(),
            semantic_refs: Vec::new(),
            assertions: Vec::new(),
            assembly: Some(
                AssemblyModel {
                    components: vec![Component::new(
                        ComponentId::new("component:bracket").expect("id"),
                        "parts/bracket.ocad.d",
                        DocumentId::new("doc:bracket_001").expect("id"),
                    )],
                    instances: vec![
                        Instance::new(
                            InstanceId::new("instance:left").expect("id"),
                            ComponentId::new("component:bracket").expect("id"),
                            Placement::identity(),
                            "Left",
                        ),
                        Instance::new(
                            InstanceId::new("instance:right").expect("id"),
                            ComponentId::new("component:bracket").expect("id"),
                            Placement::identity(),
                            "Right",
                        ),
                    ],
                    ..Default::default()
                }
                .sorted_deterministic(),
            ),
            drawing: None,
            attachments: Default::default(),
        };
        write_expanded_dir(&doc_path, &doc).expect("write");

        let request = JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: serde_json::json!(16),
            method: "opencad.query_document".into(),
            params: serde_json::json!({
                "path": doc_path.to_str().expect("path"),
                "query": { "kind": "list_assembly_instances" },
            }),
        };
        let response = handle_agent_request(&request);
        assert!(response.error.is_none(), "{:?}", response.error);
        let result = response.result.expect("result");
        assert_eq!(result["kind"], "assembly_instances");
        let items = result["items"].as_array().expect("items");
        assert_eq!(items.len(), 2);
    }

    #[test]
    fn explain_document_via_json_rpc() {
        let dir = tempdir().expect("tempdir");
        let doc_path = dir.path().join("bracket.ocad.d");
        let part = bracket_with_hole().expect("model");
        let metadata = DocumentMetadata::new(
            DocumentId::new("doc:bracket_001").expect("id"),
            "Bracket with Hole",
        );
        let mut doc = OcadDocument::from_part_model(metadata, &part);
        doc.parameters = bracket_parameters();
        write_expanded_dir(&doc_path, &doc).expect("write");

        let request = JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: serde_json::json!(9),
            method: "opencad.explain_document".into(),
            params: serde_json::json!({ "path": doc_path.to_str().expect("path") }),
        };
        let response = handle_agent_request(&request);
        assert!(response.error.is_none(), "{:?}", response.error);
        let result = response.result.expect("result");
        assert_eq!(result["document_name"], "Bracket with Hole");
        assert_eq!(result["feature_count"], 4);
        assert!(result["summary"]
            .as_str()
            .expect("summary")
            .contains("feature:hole_mount:hole"));
    }
}
