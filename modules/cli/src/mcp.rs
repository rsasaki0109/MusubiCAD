//! `musubicad mcp`: Model Context Protocol server on stdio (ADR-014).
//!
//! A thin adapter: every tool delegates to an existing Agent API method or to
//! a file-layer function the CLI already uses, so MCP adds no mutation path.

use std::io::{self, BufRead, Write};
use std::path::Path;

use opencad_ai::{authoring_patch, JsonRpcRequest};
use opencad_core::{OpenCadError, Result};
use opencad_file::{document_design_state, read_ocad};
use serde_json::{json, Map, Value};

use crate::agent::handle_agent_request_with_plugins;
use crate::plugin::PluginHost;
use crate::review::{generate_review, ReviewArgs};

/// Protocol versions this server can speak, newest first.
pub const SUPPORTED_PROTOCOL_VERSIONS: [&str; 4] =
    ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

const PATCH_SCHEMA_URI: &str = "musubicad://schema/design-patch";
const GUIDE_URI: &str = "musubicad://guide/structural-patch";
const PATCH_SCHEMA: &str = include_str!("../../../schemas/ocad.patch.schema.json");
const GUIDE: &str = include_str!("../../../docs/api/mcp-authoring-guide.md");

const INSTRUCTIONS: &str =
    "MusubiCAD is a parametric CAD whose source of truth is a Design Graph. \
Change designs only with typed DesignPatch operations: call patch_dry_run first, fix every \
reported problem until verification.passed is true, declare expected_effects (such as \
mass_delta_kg) so the change is checked against its intent, optionally call review_patch \
for a visual before/after, then patch_apply, which refuses unverified changes. \
Read the resource musubicad://guide/structural-patch before authoring new objects and \
musubicad://schema/design-patch for the exact JSON shape. Lengths are meters, angles radians.";

/// How a tool is executed.
enum Handler {
    /// Forward the arguments unchanged as params of an Agent API method.
    Agent(&'static str),
    Review,
    Authoring,
    ImportStep,
    Preview,
}

struct Tool {
    name: &'static str,
    description: &'static str,
    handler: Handler,
    schema: fn() -> Value,
}

/// `project_root` plus the given string arguments, for the `lib_*` tools.
fn lib_schema(extra: &[(&str, &str, bool)]) -> Value {
    let mut properties = Map::new();
    properties.insert(
        "project_root".into(),
        json!({"type": "string", "description": "Directory that holds musubicad-lib-table.json"}),
    );
    let mut required = vec![json!("project_root")];
    for (name, description, needed) in extra {
        properties.insert(
            (*name).into(),
            json!({"type": "string", "description": description}),
        );
        if *needed {
            required.push(json!(name));
        }
    }
    json!({"type": "object", "properties": properties, "required": required, "additionalProperties": false})
}

fn path_schema() -> Value {
    json!({
        "type": "object",
        "properties": { "path": { "type": "string", "description": "Path to a .ocad file or .ocad.d directory" } },
        "required": ["path"]
    })
}

fn patch_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "path": { "type": "string", "description": "Path to a .ocad file or .ocad.d directory" },
            "patch": { "type": "object", "description": format!("DesignPatch; see resource {PATCH_SCHEMA_URI}") },
            "verify": { "type": "boolean", "description": "Regenerate and check expected effects (default true). Set false only for a staged authoring step that cannot regenerate yet." },
            "history": { "type": ["object","null"], "description": "Opaque backend document history returned by a previous verified edit; preserve it unchanged." }
        },
        "required": ["path", "patch"]
    })
}

fn tools() -> Vec<Tool> {
    vec![
        Tool {
            name: "new_document",
            description: "Create an empty part, assembly, or drawing document at a new path. Refuses to overwrite.",
            handler: Handler::Agent("opencad.new_document"),
            schema: || json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "New .ocad.d directory or .ocad file path" },
                    "kind": { "enum": ["part", "assembly", "drawing"] },
                    "document_id": { "type": "string", "description": "Stable ID such as doc:flange; derived from name when omitted" },
                    "name": { "type": "string" }
                },
                "required": ["path", "kind", "name"]
            }),
        },
        Tool {
            name: "inspect_document",
            description: "Summarize a document: kind, parameters, features, sketches.",
            handler: Handler::Agent("opencad.inspect"),
            schema: path_schema,
        },
        Tool {
            name: "validate_document",
            description: "Validate a document's schema and checksums, and warn about sketches that a parameter edit can move or skew.",
            handler: Handler::Agent("opencad.validate"),
            schema: path_schema,
        },
        Tool {
            name: "explain_document",
            description: "Explain a document's design intent in plain language.",
            handler: Handler::Agent("opencad.explain_document"),
            schema: path_schema,
        },
        Tool {
            name: "query_document",
            description: "Run a typed design query (for example list_parameters, list_features, semantic references, or inspect_parameter / inspect_reference for what drives an item and what an edit to it would change).",
            handler: Handler::Agent("opencad.query_document"),
            schema: || json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string" },
                    "query": { "type": "object", "description": "DesignQuery, e.g. {\"kind\": \"list_parameters\"}" }
                },
                "required": ["path", "query"]
            }),
        },
        Tool {
            name: "bom_document",
            description: "Regenerate every assembly source and count leaf part occurrences, including patterns and repeated subassemblies, with structured instance provenance. Optionally export a deterministic JSON/CSV table outside the source documents. Missing or failed children refuse output.",
            handler: Handler::Agent("opencad.bom_document"),
            schema: || json!({"type":"object","properties":{"path":{"type":"string"},"output":{"type":"string"}},"required":["path"],"additionalProperties":false}),
        },
        Tool {
            name: "inspect_libraries",
            description: "Read the part library panel state of an assembly: its project's pinned libraries, every insertable entry with exposed parameters, and the library components and instance overrides the assembly already uses, with the assembly's design-state revision. Refuses non-assembly documents; a project without a library table gives an empty catalogue with the reason. Read-only.",
            handler: Handler::Agent("opencad.inspect_libraries"),
            schema: path_schema,
        },
        Tool {
            name: "plan_library_insert",
            description: "Review inserting a library entry into an assembly: current revision from inspect_libraries, reference nickname:entry, instance name, translation as three length literals and optional rotation as three angle literals about global X, Y, Z (applied X then Y then Z), and optional exposed-parameter overrides. Resolves the pinned entry, admits overrides, reuses or adds the component, assigns free IDs and regenerates; returns the DesignPatch, the new instance's volume and bounds, and the BOM line it joins. Writes nothing.",
            handler: Handler::Agent("opencad.plan_library_insert"),
            schema: || library_insert_schema(false),
        },
        Tool {
            name: "apply_library_insert",
            description: "Re-plan and apply a library insert through DesignPatch history, writing the assembly only if it did not change during verification. Stale revisions, unexposed or out-of-range overrides, tampered libraries and regeneration failures refuse without writing.",
            handler: Handler::Agent("opencad.apply_library_insert"),
            schema: || library_insert_schema(true),
        },
        Tool {
            name: "plan_library_override",
            description: "Review editing one exposed-parameter override of a library instance in an assembly: current revision from inspect_libraries, instance ID, parameter name, and an explicit unit-bearing value, or null to return to the library default. Refuses non-library instances, unexposed parameters and values the entry does not admit; returns the DesignPatch, the instance's volume and bounds before and after, and the BOM lines it leaves and joins. An unchanged value is a no-op. Writes nothing.",
            handler: Handler::Agent("opencad.plan_library_override"),
            schema: || library_override_schema(false),
        },
        Tool {
            name: "apply_library_override",
            description: "Re-plan and apply a library override edit through DesignPatch history, writing the assembly only if it did not change during verification. A no-op writes nothing; stale revisions, refused values and regeneration failures refuse without writing.",
            handler: Handler::Agent("opencad.apply_library_override"),
            schema: || library_override_schema(true),
        },
        Tool {
            name: "lib_list",
            description: "List the part libraries pinned in a project's musubicad-lib-table.json, with each pin's status and entry names. Read-only.",
            handler: Handler::Agent("opencad.lib_list"),
            schema: || lib_schema(&[]),
        },
        Tool {
            name: "lib_show",
            description: "Show one library entry (reference nickname:entry): its document, description, tags and the exposed parameters an instance may override, with their units and allowed values or ranges. Read-only.",
            handler: Handler::Agent("opencad.lib_show"),
            schema: || lib_schema(&[("reference", "Library entry as nickname:entry", true)]),
        },
        Tool {
            name: "lib_search",
            description: "Search a project's libraries by entry name, tag or description (case-insensitive). Use it to choose a verified library part instead of modelling one. Read-only.",
            handler: Handler::Agent("opencad.lib_search"),
            schema: || lib_schema(&[("query", "Text to look for", true)]),
        },
        Tool {
            name: "lib_verify",
            description: "Check each library pin, hash every entry file, and regenerate every entry at its defaults and at each allowed value or range bound of its exposed parameters. Read-only; passed is false on any failure.",
            handler: Handler::Agent("opencad.lib_verify"),
            schema: || lib_schema(&[("nickname", "Limit the check to one library", false)]),
        },
        Tool {
            name: "lib_pin",
            description: "Re-pin one library in musubicad-lib-table.json to the revision of its files on disk, after a reviewed library change. Refuses if any entry file does not match its checksums. Writes only the project table, never a document.",
            handler: Handler::Agent("opencad.lib_pin"),
            schema: || lib_schema(&[("nickname", "Library nickname to re-pin", true)]),
        },
        Tool {
            name: "inspect_dxf",
            description: "Inspect text DXF version, declared units and entity counts by layer before selecting planar geometry for import. Does not change a CAD document.",
            handler: Handler::Agent("opencad.inspect_dxf"),
            schema: || json!({"type":"object","properties":{"dxf_path":{"type":"string"}},"required":["dxf_path"],"additionalProperties":false}),
        },
        Tool {
            name: "import_stl",
            description: "Import a bounded ASCII/binary STL as one connected closed oriented solid through verified DesignPatch/history. source_unit is mandatory because STL has no unit. Refuse open, disconnected, degenerate or self-intersecting geometry. dry_run verifies without writing; returned history supports undo/redo.",
            handler: Handler::Agent("opencad.import_stl"),
            schema: || json!({"type":"object","properties":{"path":{"type":"string"},"stl_path":{"type":"string"},"feature_id":{"type":"string"},"source_unit":{"enum":["m","mm","cm","in"]},"name":{"type":"string"},"transform":{"type":"object"},"dry_run":{"type":"boolean"},"history":{"type":"object"}},"required":["path","stl_path","feature_id","source_unit"],"additionalProperties":false}),
        },
        Tool {
            name: "inspect_articulation_source",
            description: "Inspect exact child assembly document/revision and independent joint IDs before authoring parent-owned articulated copies. Read-only; rejects missing/invalid sources and reports unsupported hierarchical scopes.",
            handler: Handler::Agent("opencad.inspect_articulation_source"),
            schema: path_schema,
        },
        Tool {
            name: "inspect_joint_pose",
            description: "Inspect mechanical assembly poses using exact declared joint IDs and explicit-unit coordinates (90deg, 0.5rad, 20mm, 0.02m). Derive coupled gear/rack followers and refuse conflicts, limits or mismatched units. Returns SI positions and world placements without writing.",
            handler: Handler::Agent("opencad.inspect_joint_pose"),
            schema: || json!({"type":"object","properties":{"path":{"type":"string"},"positions":{"type":"object","additionalProperties":{"type":"string"}}},"required":["path"],"additionalProperties":false}),
        },
        Tool {
            name: "inspect_projected_sketch",
            description: "Resolve and inspect an associated projected_sketch feature from its semantic source bindings. Returns derived SI coordinates and bindings without writing the document. Generated coordinates are not authored source; edit upstream geometry or replace the projection definition through verified DesignPatch/history.",
            handler: Handler::Agent("opencad.inspect_projected_sketch"),
            schema: || json!({"type":"object","properties":{"path":{"type":"string"},"feature_id":{"type":"string"}},"required":["path","feature_id"],"additionalProperties":false}),
        },
        Tool {
            name: "plan_offset",
            description: "Plan an independent analytic offset copy of explicitly ordered convex CCW lines/tangent arcs or one circle. Signed distance_m is positive outward. Caller supplies all fresh destination IDs. Does not copy constraints or create persistent source association. Returns a revision-guarded DesignPatch; apply through verified patch tools. Concavity, collapse and non-tangent arc joins refuse.",
            handler: Handler::Agent("opencad.plan_offset"),
            schema: || json!({"type":"object","required":["path","edit"],"properties":{"path":{"type":"string"},"edit":{"type":"object","required":["source_sketch_id","curve_ids","distance_m","association","join","destination_sketch_id","name","destination_curve_ids","destination_point_ids"],"properties":{"source_sketch_id":{"type":"string"},"curve_ids":{"type":"array","items":{"type":"string"},"minItems":1,"maxItems":256,"uniqueItems":true},"distance_m":{"type":"number"},"association":{"enum":["independent_copy"]},"join":{"enum":["mitre_tangent"]},"destination_sketch_id":{"type":"string"},"name":{"type":"string"},"destination_curve_ids":{"type":"array","items":{"type":"string"},"uniqueItems":true},"destination_point_ids":{"type":"array","items":{"type":"string"},"uniqueItems":true}},"additionalProperties":false}},"additionalProperties":false}),
        },
        Tool {
            name: "plan_curve_edit",
            description: "Plan an analytic trim/extension of a stored line or arc against a finite line/circle/arc cutter in the same sketch. Preserve shared old endpoints by supplying a new point ID. Constraint removal and ambiguous intersection selection are explicit. Returns a revision-guarded DesignPatch with a solved-endpoint expected effect; review and apply through existing verified patch tools. Does not write.",
            handler: Handler::Agent("opencad.plan_curve_edit"),
            schema: || json!({"type":"object","required":["path","edit"],"properties":{"path":{"type":"string"},"edit":{"type":"object","required":["sketch_id","target_id","cutter_id","mode","end","new_point_id"],"properties":{"sketch_id":{"type":"string"},"target_id":{"type":"string"},"cutter_id":{"type":"string"},"mode":{"enum":["trim","extend"]},"end":{"enum":["start","end"]},"new_point_id":{"type":"string"},"intersection_index":{"type":"integer","minimum":0},"remove_constraints":{"type":"array","items":{"type":"string"},"uniqueItems":true}},"additionalProperties":false}},"additionalProperties":false}),
        },
        Tool {
            name: "import_dxf",
            description: "Import explicitly selected planar LINE/CIRCLE/ARC/straight LWPOLYLINE layers into an authored sketch through verified DesignPatch/history. Units must be declared or supplied and agree. Unsupported selected geometry refuses changes. dry_run verifies without writing; returned history supports undo/redo.",
            handler: Handler::Agent("opencad.import_dxf"),
            schema: || json!({"type":"object","properties":{"path":{"type":"string"},"dxf_path":{"type":"string"},"sketch_id":{"type":"string"},"feature_id":{"type":"string"},"layers":{"type":"array","items":{"type":"string"},"minItems":1,"uniqueItems":true},"source_unit":{"enum":["m","mm","cm","in"]},"name":{"type":"string"},"dry_run":{"type":"boolean"},"history":{"type":"object"}},"required":["path","dxf_path","sketch_id","feature_id","layers"],"additionalProperties":false}),
        },
        Tool {
            name: "authoring_patch",
            description: "Express an existing document as one structural DesignPatch that rebuilds it from an empty document. Use it as a worked example of patch syntax.",
            handler: Handler::Authoring,
            schema: path_schema,
        },
        Tool {
            name: "patch_dry_run",
            description: "Check a DesignPatch without writing: validation messages, semantic diff, change impact, and `verification` (regenerates before/after; reports mass, bounds, interference, declared expected_effects, and, when the patched part does not regenerate, regeneration_failure: the failing feature, the features it blocks, and the body it was building on). Fix every problem until verification.passed is true.",
            handler: Handler::Agent("opencad.patch_dry_run_document"),
            schema: patch_schema,
        },
        Tool {
            name: "review_patch",
            description: "Regenerate before/after geometry for a DesignPatch and write review.html, review.json, and (when a GPU is available) images to output_dir without changing the document.",
            handler: Handler::Review,
            schema: || json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string" },
                    "patch": { "type": "object" },
                    "output_dir": { "type": "string", "description": "Directory for review artifacts" }
                },
                "required": ["path", "patch", "output_dir"]
            }),
        },
        Tool {
            name: "patch_apply",
            description: "Validate, regenerate, and apply a DesignPatch, then write the document. Refuses (document unchanged) when validation fails, the patched model does not regenerate, or a declared expected_effect is not met. Returns the verification evidence; `warnings` names cuts that now miss their body.",
            handler: Handler::Agent("opencad.patch_apply_document"),
            schema: patch_schema,
        },
        Tool {
            name: "list_features",
            description: "Read backend feature rows, admitted length fields, authored closed profiles and current source revision for the part editor. Does not write.",
            handler: Handler::Agent("opencad.list_features"),
            schema: path_schema,
        },
        Tool {
            name: "plan_feature_edit",
            description: "Verify an explicit-unit part feature form on a disposable candidate. create_extrude, set_extent, set_count, set_expression, move, suppress. Returns the concrete revision-guarded DesignPatch and SI analytic evidence without writing.",
            handler: Handler::Agent("opencad.plan_feature_edit"),
            schema: feature_edit_schema,
        },
        Tool {
            name: "apply_feature_edit",
            description: "Reverify and publish a reviewed feature edit through the same backend as Tauri. Stale revision, dependency, units, geometry and required assertion failures retain source/history. Returns tree, opaque history and SI evidence.",
            handler: Handler::Agent("opencad.apply_feature_edit"),
            schema: feature_edit_schema,
        },
        Tool { name: "inspect_hole_creation", description: "Read current original rectangular stock, owned semantic end entries and admitted existing exact circle axes with matching standards and SI contact dimensions. No invented faces, workplanes, axes or source writes.", handler: Handler::Agent("opencad.inspect_hole_creation"), schema: path_schema },
        Tool { name: "plan_hole_create", description: "Review a source-bound standard bore, counterbore or countersink on an advertised stock/entry/circle tuple. Require current document identity/revision, explicit standard and unit-bearing depth/seat dimensions. Backend assigns feature ID and verifies actual removal, first moments, closed mesh and assertions without writing.", handler: Handler::Agent("opencad.plan_hole_create"), schema: hole_create_schema },
        Tool { name: "apply_hole_create", description: "Reverify and atomically create an admitted standard hole through the same DesignPatch/history gateway as Tauri. Preserve original stock, circle axis and reference sources; stale, ownership, units, containment, kernel and assertion failures refuse without publication.", handler: Handler::Agent("opencad.apply_hole_create"), schema: hole_create_schema },
        Tool { name: "inspect_revolve_creation", description: "Read document identity/revision, a free feature ID and every admitted rectangle/axis pair with SI radii and height. Axes are global +/-X, +/-Y, +/-Z through the origin and existing datum axes. Offered only before the part has a body; no source writes.", handler: Handler::Agent("opencad.inspect_revolve_creation"), schema: path_schema },
        Tool { name: "plan_revolve_create", description: "Review a revolve of an advertised rectangle/axis pair. Require current document identity/revision and an angle with explicit units or an angle parameter, above 0 and at most 360 deg, right-handed about the axis direction. Verifies volume, centre of mass, world bounds, closed mesh and assertions without writing.", handler: Handler::Agent("opencad.plan_revolve_create"), schema: revolve_create_schema },
        Tool { name: "apply_revolve_create", description: "Reverify and atomically create an admitted revolve through the same DesignPatch/history gateway as Tauri. Sketch, datum axis and parameter sources stay unchanged; stale, unit, axis, kernel and assertion failures refuse without publication.", handler: Handler::Agent("opencad.apply_revolve_create"), schema: revolve_create_schema },
        Tool { name: "inspect_fillet_creation", description: "Read document identity/revision, a free feature ID and the straight outer edges that can be rounded on the current body: single top edges on the +x, -x, +y or -y side, single vertical edges at the four outer corners, and full perimeters of outer rectangular faces, with SI length, centre and radius limit. No source writes.", handler: Handler::Agent("opencad.inspect_fillet_creation"), schema: path_schema },
        Tool { name: "plan_fillet_create", description: "Review a constant-radius fillet on one advertised selection. Require current document identity/revision and a radius with explicit units or a length parameter. Adds a semantic reference when needed; verifies the removed volume, its position, outer size, closed mesh and assertions without writing.", handler: Handler::Agent("opencad.plan_fillet_create"), schema: fillet_create_schema },
        Tool { name: "apply_fillet_create", description: "Reverify and atomically create an admitted fillet through the same DesignPatch/history gateway as Tauri. Existing features, references and parameters stay unchanged; stale, unit, selection, kernel and assertion failures refuse without publication.", handler: Handler::Agent("opencad.apply_fillet_create"), schema: fillet_create_schema },
        Tool { name: "inspect_chamfer_creation", description: "Read document identity/revision, a free feature ID and the straight outer edges that can be cut on the current body: single top edges on the +x, -x, +y or -y side, single vertical edges at the four outer corners, and full perimeters of outer rectangular faces, with SI length, centre and distance limit. No source writes.", handler: Handler::Agent("opencad.inspect_chamfer_creation"), schema: path_schema },
        Tool { name: "plan_chamfer_create", description: "Review a chamfer with equal distances on both faces on one advertised selection. Require current document identity/revision and a distance with explicit units or a length parameter. Adds a semantic reference when needed; verifies the removed volume, its position, outer size, closed mesh and assertions without writing.", handler: Handler::Agent("opencad.plan_chamfer_create"), schema: chamfer_create_schema },
        Tool { name: "apply_chamfer_create", description: "Reverify and atomically create an admitted chamfer through the same DesignPatch/history gateway as Tauri. Existing features, references and parameters stay unchanged; stale, unit, selection, kernel and assertion failures refuse without publication.", handler: Handler::Agent("opencad.apply_chamfer_create"), schema: chamfer_create_schema },
        Tool { name: "inspect_shell_creation", description: "Read document identity/revision, a free feature ID, the size and vertical corner radii of the current body, and the outer faces that can be opened when it is hollowed. Offered for a plain upright box, optionally with rounded vertical corners (then only top and bottom open). No source writes.", handler: Handler::Agent("opencad.inspect_shell_creation"), schema: path_schema },
        Tool { name: "plan_shell_create", description: "Review hollowing the box to one inward wall thickness with the chosen faces open. Require current document identity/revision and a thickness with explicit units or a length parameter. Adds semantic face references when needed; verifies the hollow's volume and position, outer size, closed mesh and assertions without writing.", handler: Handler::Agent("opencad.plan_shell_create"), schema: shell_create_schema },
        Tool { name: "apply_shell_create", description: "Reverify and atomically create an admitted shell through the same DesignPatch/history gateway as Tauri. Existing features, references and parameters stay unchanged; stale, unit, face, kernel and assertion failures refuse without publication.", handler: Handler::Agent("opencad.apply_shell_create"), schema: shell_create_schema },
        Tool { name: "inspect_pattern_creation", description: "Read document identity/revision, a free feature ID, the largest count, and each separate extruded solid that can be repeated on an earlier body, with its volume and centre and the vertical axis through the middle of that body. Both bodies must be unused by other features. No source writes.", handler: Handler::Agent("opencad.inspect_pattern_creation"), schema: path_schema },
        Tool { name: "plan_pattern_create", description: "Review cutting or joining equal copies of one advertised solid in a straight row or around the advertised vertical axis. Require current document identity/revision; a row also needs a spacing with explicit units or a length parameter. Count includes the original. Verifies that every copy changes the same volume at its place, the closed mesh and assertions without writing.", handler: Handler::Agent("opencad.plan_pattern_create"), schema: pattern_create_schema },
        Tool { name: "apply_pattern_create", description: "Reverify and atomically create an admitted pattern through the same DesignPatch/history gateway as Tauri. Existing features, references and parameters stay unchanged; stale, unit, overlapping or missing copies, kernel and assertion failures refuse without publication.", handler: Handler::Agent("opencad.apply_pattern_create"), schema: pattern_create_schema },
        Tool { name: "inspect_loft_creation", description: "Read document identity/revision, a free feature ID, the modes offered now, the current body for join and cut, and the sketch outlines (circles and convex straight-sided polygons) that can be lofted. Outlines with the same group fit together; height_m gives their order. No source writes.", handler: Handler::Agent("opencad.inspect_loft_creation"), schema: path_schema },
        Tool { name: "plan_loft_create", description: "Review a smooth solid through 2 to 5 returned outlines of one group, listed in order from one end to the other. Require current document identity/revision. new_body needs a part without a body; join and cut use the current body. Verifies the solid against an independent prediction, any combination, the closed mesh and assertions without writing.", handler: Handler::Agent("opencad.plan_loft_create"), schema: loft_create_schema },
        Tool { name: "apply_loft_create", description: "Reverify and atomically create an admitted loft through the same DesignPatch/history gateway as Tauri. Existing features, references and parameters stay unchanged; stale, misordered, incompatible, folding, kernel and assertion failures refuse without publication.", handler: Handler::Agent("opencad.apply_loft_create"), schema: loft_create_schema },
        Tool { name: "inspect_plane_creation", description: "Read document identity/revision, a free feature ID, the global planes and the existing datum planes a new plane can start from, each with its frame (origin in metres). No source writes.", handler: Handler::Agent("opencad.inspect_plane_creation"), schema: path_schema },
        Tool { name: "plan_plane_create", description: "Review a construction plane parallel to one global plane or listed datum plane, moved along its normal by a signed non-zero offset with units or length parameters. Require current document identity/revision. Returns the verified frame without writing.", handler: Handler::Agent("opencad.plan_plane_create"), schema: plane_create_schema },
        Tool { name: "apply_plane_create", description: "Reverify and atomically create the offset plane through the same DesignPatch/history gateway as Tauri. Existing features, sketches and parameters stay unchanged. New sketches and lofts can then use it.", handler: Handler::Agent("opencad.apply_plane_create"), schema: plane_create_schema },
        Tool { name: "inspect_sweep_creation", description: "Read document identity/revision, a free feature ID, the modes offered now, the current body for join and cut, and every pair of a closed outline and an open path that starts on it at a right angle, with path length and ends in metres. No source writes.", handler: Handler::Agent("opencad.inspect_sweep_creation"), schema: path_schema },
        Tool { name: "plan_sweep_create", description: "Review a solid made by moving one returned outline along its path of lines and smoothly joined arcs. Require current document identity/revision. new_body needs a part without a body; join and cut use the current body. Verifies the solid against an exact independent prediction, any combination, the closed mesh and assertions without writing.", handler: Handler::Agent("opencad.plan_sweep_create"), schema: sweep_create_schema },
        Tool { name: "apply_sweep_create", description: "Reverify and atomically create an admitted sweep through the same DesignPatch/history gateway as Tauri. Existing features, sketches and parameters stay unchanged; sharp corners, bends too tight for the outline, self-crossing sweeps and stale requests refuse without publication.", handler: Handler::Agent("opencad.apply_sweep_create"), schema: sweep_create_schema },
        Tool { name: "plan_sketch_offset", description: "Review an independent analytic offset on the same source workplane. Require current document identity/revision, explicit ordered ordinary authored curve IDs, constant unit-bearing positive distance, outward/inward side and name. Backend assigns globally free sketch/owner/entity IDs; returns solved candidate and verified whole-document evidence without writing. Convex CCW/tangent joins or one circle only; no association or constraints copied.", handler: Handler::Agent("opencad.plan_sketch_offset"), schema: sketch_offset_schema },
        Tool { name: "apply_sketch_offset", description: "Reverify and atomically publish an independent offset sketch and owner using the same DesignPatch/history gateway as Tauri. Refuse stale identity/revision, unsupported topology, units, collapse or assertions without source/history writes.", handler: Handler::Agent("opencad.apply_sketch_offset"), schema: sketch_offset_schema },
        Tool { name: "inspect_sketch_creation", description: "Read part identity/revision, deterministic free sketch/owner IDs, global planes and source-bound regenerated datum-plane choices without writing.", handler: Handler::Agent("opencad.inspect_sketch_creation"), schema: path_schema },
        Tool { name: "plan_sketch_create", description: "Review atomic empty sketch/owner creation on exactly one global or admitted existing datum plane. Require current document identity/revision and stable IDs; verify candidate without writes.", handler: Handler::Agent("opencad.plan_sketch_create"), schema: sketch_create_schema },
        Tool { name: "apply_sketch_create", description: "Reverify and atomically create the reviewed source-bound sketch/owner through DesignPatch and history. Refuse stale identity/revision or ID collisions without writes.", handler: Handler::Agent("opencad.apply_sketch_create"), schema: sketch_create_schema },
        Tool { name: "inspect_sketches", description: "Read admitted authored global/datum sketches, solved local SI entities/remaining DOF, original source associations, constraint target catalogs/suggested IDs and regenerated display frames without writing.", handler: Handler::Agent("opencad.inspect_sketches"), schema: path_schema },
        Tool { name: "inspect_sketch_curve_edit", description: "Read source-bound analytic trim/extend intersections and a globally free endpoint ID without choosing a branch or applying a candidate. Use explicit target/cutter/mode/end and current identity/revision, then choose an intersection for a sole curve_edit sketch form.", handler: Handler::Agent("opencad.inspect_sketch_curve_edit"), schema: sketch_curve_edit_schema },
        Tool { name: "plan_sketch_edit", description: "Plan a bounded revision-guarded sketch form batch: point, line, opposite-corner rectangle, constant centre/start/end-direction arc (CW/CCW, optional radial closure, optionally from or to an existing point), circle, numeric ellipse, constant centre/major/point-on-ellipse creation (ellipse_axes), construction flags, basic constraints and a sole curve_edit with explicit branch/end/removals. Inputs require explicit units; arc, ellipse_axes and curve_edit require document identity. Return solved candidate and native verified DesignPatch without writing.", handler: Handler::Agent("opencad.plan_sketch_edit"), schema: sketch_edit_schema },
        Tool { name: "apply_sketch_edit", description: "Reverify and atomically apply the same sketch commands as Tauri; preserve source/history on stale, unit, solve, profile or geometry failure.", handler: Handler::Agent("opencad.apply_sketch_edit"), schema: sketch_edit_schema },
        Tool {
            name: "inspect_selection_frame",
            description: "Rebuild a native part scene and read source/scene revisions and uniquely admitted semantic selection bindings. Does not write or rasterize. This is the same geometry/source evidence used by the Tauri preview and pick queries.",
            handler: Handler::Agent("opencad.inspect_selection_frame"),
            schema: path_schema,
        },
        Tool {
            name: "plan_selection_edit",
            description: "Plan a dimension edit from a backend selection binding returned by pick_document or inspect_selection_frame. Requires exact source/scene revisions and stable target face_ref or authored sketch/entity IDs. Missing, ambiguous, consumed, unsupported or stale bindings refuse; feature-name hints never bind a mutation. Returns a concrete verified DesignPatch without writing.",
            handler: Handler::Agent("opencad.plan_selection_edit"),
            schema: selection_edit_schema,
        },
        Tool {
            name: "apply_selection_edit",
            description: "Rebind and verify a reviewed selection dimension edit through the same backend as Tauri. Preserves source/history on failure and returns native geometry evidence, current tree and opaque history.",
            handler: Handler::Agent("opencad.apply_selection_edit"),
            schema: selection_edit_schema,
        },
        Tool {
            name: "regen_document",
            description: "Regenerate geometry and report mass, bounds, references, and assertions. `warnings` names cuts that miss their body, also in the parts of an assembly.",
            handler: Handler::Agent("opencad.regen_document"),
            schema: path_schema,
        },
        Tool {
            name: "inspect_regeneration",
            description: "Regenerate a part in memory without writing it and, when it fails, name the first failing sketch or feature, the error, the features that completed (with the last usable body's volume and mass), the features the failure blocks, and those never reached. `warnings` names cuts that miss their body. Use it to find what to repair.",
            handler: Handler::Agent("opencad.inspect_regeneration_document"),
            schema: path_schema,
        },
        Tool {
            name: "import_step",
            description: "Import a STEP file (millimetres) into a part as a fixed imported solid: new body, or join/cut against target_feature. Writes the document.",
            handler: Handler::ImportStep,
            schema: || json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Part .ocad.d or .ocad" },
                    "step_path": { "type": "string", "description": "STEP file to import" },
                    "feature_id": { "type": "string", "description": "New feature ID, e.g. feature:motor" },
                    "name": { "type": "string" },
                    "operation": { "enum": ["new_body", "join", "cut"] },
                    "target_feature": { "type": "string" },
                    "translation_mm": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 }
                },
                "required": ["path", "step_path", "feature_id"]
            }),
        },
        Tool {
            name: "preview_document",
            description: "Render a PNG image of a part or assembly (no GPU needed) and return it as an image you can look at, plus its bounds in mm. Use it to check a change visually: views iso (default), front, top, right. With compare_to it shows what changed between two versions of a part: added material green, removed red, unchanged grey, with exact volumes.",
            handler: Handler::Preview,
            schema: || json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Part or assembly .ocad.d / .ocad" },
                    "view": { "enum": ["iso", "front", "top", "right"] },
                    "width": { "type": "integer", "minimum": 16, "maximum": 2048 },
                    "height": { "type": "integer", "minimum": 16, "maximum": 2048 },
                    "exploded_view": { "type": "string", "description": "Optional persisted assembly view ID, e.g. view:exploded; renders presentation only, not mechanical motion" },
                    "compare_to": { "type": "string", "description": "Optional base version of the same part (.ocad.d / .ocad) to compare with; not for assemblies" },
                    "style": { "enum": ["plain", "studio", "dark"], "description": "plain (default) for checking; studio or dark for an image to share" }
                },
                "required": ["path"]
            }),
        },
        Tool {
            name: "export_document",
            description: "Regenerate and export geometry: .step/.stp (millimetre B-rep for other CAD/CAM tools), .stl (mesh), .3mf (watertight millimetre mesh for slicers; one object per assembly instance), .glb (binary glTF for viewers and the web), .svg (drawing sheet), .pdf (multi-page vector drawing with fixed embedded font), .dxf (single-sheet millimetre drawing primitives), .urdf (an assembly as a robot description with one STL per part next to it; mates become joints), or .html (an assembly as a self-contained 3D web page with one slider per joint, within its limits).",
            handler: Handler::Agent("opencad.export"),
            schema: || json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Source .ocad file or .ocad.d directory" },
                    "output": { "type": "string", "description": "Output file; the extension selects the format" }
                },
                "required": ["path", "output"]
            }),
        },
        Tool {
            name: "reach",
            description: "Can a tool point on a robot assembly reach a target? Kernel-free and fast: searches the joint limits declared in the design (mates solved first). Returns the workspace (mm), whether the target is reachable, the remaining gap in mm, each joint's angle, and a pose string for animate_joints. Use it before and after a design change that should extend reach; with gif, also writes an animation of the arm moving to that pose with the target marked.",
            handler: Handler::Agent("opencad.reach_document"),
            schema: || json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Assembly .ocad.d" },
                    "tool": { "type": "string", "description": "Instance carrying the tool, such as gripper" },
                    "point_m": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3, "description": "Tool point in that part's frame, metres (default its origin)" },
                    "target_m": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3, "description": "World target, metres" },
                    "tolerance_m": { "type": "number", "exclusiveMinimum": 0, "description": "default 0.0005" },
                    "gif": { "type": "string", "description": "Optional .gif path; needs target_m" },
                    "frames_per_move": { "type": "integer", "minimum": 1 },
                    "view": { "enum": ["iso", "front", "top", "right"] },
                    "style": { "enum": ["studio", "dark", "plain"], "description": "default studio" },
                    "width": { "type": "integer", "minimum": 16, "maximum": 2048 },
                    "height": { "type": "integer", "minimum": 16, "maximum": 2048 },
                    "aspect": { "type": "string", "description": "W:H such as 16:9, 1:1, 9:16; instead of height" },
                    "fps": { "type": "integer", "minimum": 1 },
                    "caption": { "type": "boolean", "description": "label frames with the values (default true)" }
                },
                "required": ["path", "tool"]
            }),
        },
        Tool {
            name: "animate_joints",
            description: "Write a GIF of a robot assembly moving through its joints (no GPU needed). Poses are keyframes such as \"shoulder=60deg,elbow=-45deg\" (deg or rad; mm or m for prismatic joints); without poses every joint swings to 60% of its limits. Poses past a declared limit are refused. Returns the frames written and the range each joint covered.",
            handler: Handler::Agent("opencad.animate_joints_document"),
            schema: || json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Assembly .ocad.d" },
                    "output": { "type": "string", "description": "Output .gif" },
                    "poses": { "type": "array", "items": { "type": "string" } },
                    "frames_per_move": { "type": "integer", "minimum": 1 },
                    "view": { "enum": ["iso", "front", "top", "right"] },
                    "style": { "enum": ["studio", "dark", "plain"], "description": "default studio" },
                    "width": { "type": "integer", "minimum": 16, "maximum": 2048 },
                    "height": { "type": "integer", "minimum": 16, "maximum": 2048 },
                    "aspect": { "type": "string", "description": "W:H such as 16:9, 1:1, 9:16; instead of height" },
                    "fps": { "type": "integer", "minimum": 1 },
                    "caption": { "type": "boolean", "description": "label frames with the values (default true)" }
                },
                "required": ["path", "output"]
            }),
        },
        Tool {
            name: "animate_sweep",
            description: "Write a GIF of a part or assembly regenerated at each value of one parameter, forward and back (no GPU needed). Every frame is a real regeneration through a validated set_parameter patch on an in-memory copy; the file is not changed. A value that does not regenerate stops the sweep and is named, which makes this a quick robustness check across a range. Returns each value with its size in mm.",
            handler: Handler::Agent("opencad.animate_sweep_document"),
            schema: || json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string" },
                    "output": { "type": "string", "description": "Output .gif" },
                    "param": { "type": "string", "description": "Parameter name or ID" },
                    "from": { "type": "string", "description": "Start value with a unit, such as 32mm" },
                    "to": { "type": "string", "description": "End value, same unit" },
                    "steps": { "type": "integer", "minimum": 2, "maximum": 120 },
                    "view": { "enum": ["iso", "front", "top", "right"] },
                    "style": { "enum": ["studio", "dark", "plain"], "description": "default studio" },
                    "width": { "type": "integer", "minimum": 16, "maximum": 2048 },
                    "height": { "type": "integer", "minimum": 16, "maximum": 2048 },
                    "aspect": { "type": "string", "description": "W:H such as 16:9, 1:1, 9:16; instead of height" },
                    "fps": { "type": "integer", "minimum": 1 },
                    "caption": { "type": "boolean", "description": "label frames with the values (default true)" }
                },
                "required": ["path", "output", "param", "from", "to"]
            }),
        },
        Tool {
            name: "diff_document",
            description: "Semantic diff between two documents, or between a document and a patch result.",
            handler: Handler::Agent("opencad.diff_document"),
            schema: || json!({
                "type": "object",
                "properties": {
                    "before": { "type": "string" },
                    "after": { "type": "string" },
                    "patch": { "type": "object" },
                    "geometry": { "type": "boolean" }
                },
                "required": ["before"]
            }),
        },
    ]
}

/// Agent API method behind each delegating tool (for parity checks).
fn feature_edit_schema() -> Value {
    json!({"type":"object","properties":{"path":{"type":"string"},"revision":{"type":"string"},"edit":{"type":"object","description":"FeatureEdit: operation create_extrude with id/name/sketch_feature/profile_ref/length_expr and optional mode new_body (default), join or cut, which use the current body (a cut may give through_all true instead of length_expr), and optional reversed true to run the other way from the sketch plane or symmetric true to run the length, or through_all, to each side of it or back_length_expr to also run a second length the other way; set_extent with id and extent {length_expr, or through_all true for a cut, and optional reversed, symmetric or back_length_expr} to change where an existing extrusion or hole runs (a hole takes length_expr, through_all or symmetric with length_expr), starting from the extent list_features returns; set_count with id/count (2 to 64, the original included) for a linear or circular pattern; set_expression with id/field/expr; move with id/position; suppress with id/suppressed."},"history":{"type":"object"}},"required":["path","revision","edit"],"additionalProperties":false})
}

fn selection_edit_schema() -> Value {
    json!({"type":"object","properties":{"path":{"type":"string"},"edit":{"type":"object","required":["source_revision","scene_revision","target","field","expr"],"properties":{"source_revision":{"type":"string"},"scene_revision":{"type":"string"},"target":{"type":"object","description":"{kind:face_reference,ref_id} or {kind:sketch_entity,sketch_id,entity_id}, from selection_frame.bindings"},"field":{"type":"string"},"expr":{"type":"string"}},"additionalProperties":false},"history":{"type":"object"}},"required":["path","edit"],"additionalProperties":false})
}

fn library_insert_schema(with_history: bool) -> Value {
    let literals = |description: &str| json!({"type":"array","items":{"type":"string"},"minItems":3,"maxItems":3,"description":description});
    let insert = json!({"type":"object","properties":{
        "revision":{"type":"string","description":"revision from inspect_libraries"},
        "reference":{"type":"string","description":"Library entry as nickname:entry"},
        "name":{"type":"string"},
        "translation":literals("X, Y, Z lengths such as \"25 mm\""),
        "rotation":literals("Angles about global X, Y, Z such as \"180 deg\", applied X then Y then Z"),
        "parameter_overrides":{"type":"object","additionalProperties":{"type":"string"}}
    },"required":["revision","reference","name","translation"],"additionalProperties":false});
    let mut properties = json!({"path":{"type":"string"},"insert":insert});
    if with_history {
        properties["history"] = json!({"type":["object","null"]});
    }
    json!({"type":"object","properties":properties,"required":["path","insert"],"additionalProperties":false})
}

fn library_override_schema(with_history: bool) -> Value {
    let edit = json!({"type":"object","properties":{
        "revision":{"type":"string","description":"revision from inspect_libraries"},
        "instance":{"type":"string","description":"Library instance ID"},
        "name":{"type":"string","description":"Exposed parameter name"},
        "value":{"type":["string","null"],"description":"Explicit literal such as \"12 mm\"; null removes the override"}
    },"required":["revision","instance","name"],"additionalProperties":false});
    let mut properties = json!({"path":{"type":"string"},"edit":edit});
    if with_history {
        properties["history"] = json!({"type":["object","null"]});
    }
    json!({"type":"object","properties":properties,"required":["path","edit"],"additionalProperties":false})
}

fn hole_create_schema() -> Value {
    let size = json!({"type":"string","enum":["M3","M4","M5","M6","M8","M10","M12"]});
    let standard = json!({"oneOf":[
        {"type":"object","required":["type","size","fit"],"properties":{"type":{"const":"iso273"},"size":size,"fit":{"enum":["close","normal","loose"]}},"additionalProperties":false},
        {"type":"object","required":["type","size","representation"],"properties":{"type":{"const":"iso_metric_coarse"},"size":size,"representation":{"const":"tap_drill"}},"additionalProperties":false}
    ]});
    let length = json!({"type":"string","description":"Explicit length units or same-kind length parameter; positive distance, never through-all"});
    let seat = json!({"oneOf":[
        {"type":"object","required":["type"],"properties":{"type":{"const":"none"}},"additionalProperties":false},
        {"type":"object","required":["type","diameter","depth"],"properties":{"type":{"const":"counterbore"},"diameter":length,"depth":length},"additionalProperties":false},
        {"type":"object","required":["type","diameter","included_angle"],"properties":{"type":{"const":"countersink"},"diameter":length,"included_angle":{"type":"string","description":"Explicit angle units or angle parameter; strictly between 0 and 180 deg"}},"additionalProperties":false}
    ]});
    json!({"type":"object","properties":{"path":{"type":"string"},"create":{"type":"object",
        "required":["document_id","revision","target_feature","face_ref","sketch_feature","profile_ref","standard","depth","seat","name"],
        "properties":{"document_id":{"type":"string"},"revision":{"type":"string"},"target_feature":{"type":"string"},"face_ref":{"type":"string"},"sketch_feature":{"type":"string"},"profile_ref":{"type":"string"},"standard":standard,"depth":length,"seat":seat,"name":{"type":"string","minLength":1}},"additionalProperties":false},
        "history":{"type":["object","null"]}},"required":["path","create"],"additionalProperties":false})
}

fn revolve_create_schema() -> Value {
    let axis = json!({"oneOf":[
        {"type":"object","required":["type","axis","reversed"],"properties":{"type":{"const":"global"},"axis":{"type":"string","enum":["X","Y","Z"]},"reversed":{"type":"boolean"}},"additionalProperties":false},
        {"type":"object","required":["type","feature_id"],"properties":{"type":{"const":"datum"},"feature_id":{"type":"string","description":"Existing datum axis from inspect_revolve_creation; do not submit cached coordinates"}},"additionalProperties":false}
    ]});
    json!({"type":"object","properties":{"path":{"type":"string"},"create":{"type":"object",
        "required":["document_id","revision","sketch_feature","profile_ref","axis","angle","name"],
        "properties":{"document_id":{"type":"string"},"revision":{"type":"string"},"sketch_feature":{"type":"string"},"profile_ref":{"type":"string"},"axis":axis,"angle":{"type":"string","description":"Explicit angle units or angle parameter, e.g. 360 deg; above 0 and at most 360 deg"},"name":{"type":"string","minLength":1}},"additionalProperties":false},
        "history":{"type":["object","null"]}},"required":["path","create"],"additionalProperties":false})
}

fn fillet_create_schema() -> Value {
    let selection = json!({"oneOf":[
        {"type":"object","required":["type","side"],"properties":{"type":{"const":"top_edge"},"side":{"type":"string","enum":["+x","-x","+y","-y"]}},"additionalProperties":false},
        {"type":"object","required":["type","corner"],"properties":{"type":{"const":"vertical_edge"},"corner":{"type":"string","enum":["+x+y","-x+y","+x-y","-x-y"]}},"additionalProperties":false},
        {"type":"object","required":["type","face"],"properties":{"type":{"const":"face_perimeter"},"face":{"type":"string","enum":["top","bottom","+x","-x","+y","-y"]}},"additionalProperties":false}
    ],"description":"A selection returned by inspect_fillet_creation; do not submit edge numbers or coordinates"});
    json!({"type":"object","properties":{"path":{"type":"string"},"create":{"type":"object",
        "required":["document_id","revision","selection","radius","name"],
        "properties":{"document_id":{"type":"string"},"revision":{"type":"string"},"selection":selection,"radius":{"type":"string","description":"Explicit length units or length parameter, e.g. 2 mm; below the advertised radius limit"},"name":{"type":"string","minLength":1}},"additionalProperties":false},
        "history":{"type":["object","null"]}},"required":["path","create"],"additionalProperties":false})
}

fn chamfer_create_schema() -> Value {
    let selection = json!({"oneOf":[
        {"type":"object","required":["type","side"],"properties":{"type":{"const":"top_edge"},"side":{"type":"string","enum":["+x","-x","+y","-y"]}},"additionalProperties":false},
        {"type":"object","required":["type","corner"],"properties":{"type":{"const":"vertical_edge"},"corner":{"type":"string","enum":["+x+y","-x+y","+x-y","-x-y"]}},"additionalProperties":false},
        {"type":"object","required":["type","face"],"properties":{"type":{"const":"face_perimeter"},"face":{"type":"string","enum":["top","bottom","+x","-x","+y","-y"]}},"additionalProperties":false}
    ],"description":"A selection returned by inspect_chamfer_creation; do not submit edge numbers or coordinates"});
    json!({"type":"object","properties":{"path":{"type":"string"},"create":{"type":"object",
        "required":["document_id","revision","selection","distance","name"],
        "properties":{"document_id":{"type":"string"},"revision":{"type":"string"},"selection":selection,"distance":{"type":"string","description":"Explicit length units or length parameter, e.g. 2 mm; below the advertised distance limit"},"name":{"type":"string","minLength":1}},"additionalProperties":false},
        "history":{"type":["object","null"]}},"required":["path","create"],"additionalProperties":false})
}

fn shell_create_schema() -> Value {
    json!({"type":"object","properties":{"path":{"type":"string"},"create":{"type":"object",
        "required":["document_id","revision","open_faces","thickness","name"],
        "properties":{"document_id":{"type":"string"},"revision":{"type":"string"},
            "open_faces":{"type":"array","minItems":1,"maxItems":5,"uniqueItems":true,"items":{"type":"string","enum":["top","bottom","+x","-x","+y","-y"]},"description":"Faces returned by inspect_shell_creation that are removed to form openings"},
            "thickness":{"type":"string","description":"Wall thickness measured inward, with explicit length units or a length parameter, e.g. 2 mm"},"name":{"type":"string","minLength":1}},"additionalProperties":false},
        "history":{"type":["object","null"]}},"required":["path","create"],"additionalProperties":false})
}

fn pattern_create_schema() -> Value {
    let layout = json!({"oneOf":[
        {"type":"object","required":["type","direction","spacing"],"properties":{"type":{"const":"linear"},"direction":{"type":"string","enum":["+x","-x","+y","-y","+z","-z"]},"spacing":{"type":"string","description":"Distance between neighbours with explicit length units or a length parameter, e.g. 20 mm"}},"additionalProperties":false},
        {"type":"object","required":["type"],"properties":{"type":{"const":"circular"}},"additionalProperties":false,"description":"Even steps of a full turn about the axis returned by inspect_pattern_creation"}
    ]});
    json!({"type":"object","properties":{"path":{"type":"string"},"create":{"type":"object",
        "required":["document_id","revision","source_feature","target_feature","mode","layout","count","name"],
        "properties":{"document_id":{"type":"string"},"revision":{"type":"string"},
            "source_feature":{"type":"string","description":"Solid to repeat, from inspect_pattern_creation"},"target_feature":{"type":"string","description":"Body returned with that source"},
            "mode":{"type":"string","enum":["cut","join"]},"layout":layout,
            "count":{"type":"integer","minimum":2,"maximum":64,"description":"Number of copies including the original"},"name":{"type":"string","minLength":1}},"additionalProperties":false},
        "history":{"type":["object","null"]}},"required":["path","create"],"additionalProperties":false})
}

fn loft_create_schema() -> Value {
    json!({"type":"object","properties":{"path":{"type":"string"},"create":{"type":"object",
        "required":["document_id","revision","sections","mode","name"],
        "properties":{"document_id":{"type":"string"},"revision":{"type":"string"},
            "sections":{"type":"array","minItems":2,"maxItems":5,"description":"Outlines of one group from inspect_loft_creation, in order from one end to the other","items":{"type":"object","required":["sketch_feature","profile_ref"],"properties":{"sketch_feature":{"type":"string"},"profile_ref":{"type":"string"}},"additionalProperties":false}},
            "mode":{"type":"string","enum":["new_body","join","cut"]},"name":{"type":"string","minLength":1}},"additionalProperties":false},
        "history":{"type":["object","null"]}},"required":["path","create"],"additionalProperties":false})
}

fn plane_create_schema() -> Value {
    json!({"type":"object","properties":{"path":{"type":"string"},"create":{"type":"object",
        "required":["document_id","revision","offset_expr","name"],
        "oneOf":[{"required":["plane"]},{"required":["datum_plane"]}],
        "properties":{"document_id":{"type":"string"},"revision":{"type":"string"},
            "plane":{"type":"string","enum":["XY","XZ","YZ"]},
            "datum_plane":{"type":"string","description":"Feature ID of a plane from inspect_plane_creation"},
            "offset_expr":{"type":"string","description":"Signed distance along the base normal, such as 25 mm or -height"},
            "name":{"type":"string","minLength":1}},"additionalProperties":false},
        "history":{"type":["object","null"]}},"required":["path","create"],"additionalProperties":false})
}

fn sweep_create_schema() -> Value {
    json!({"type":"object","properties":{"path":{"type":"string"},"create":{"type":"object",
        "required":["document_id","revision","sketch_feature","profile_ref","path_sketch_feature","mode","name"],
        "properties":{"document_id":{"type":"string"},"revision":{"type":"string"},
            "sketch_feature":{"type":"string","description":"Outline from one choice of inspect_sweep_creation"},
            "profile_ref":{"type":"string"},
            "path_sketch_feature":{"type":"string","description":"Path of the same choice"},
            "mode":{"type":"string","enum":["new_body","join","cut"]},"name":{"type":"string","minLength":1}},"additionalProperties":false},
        "history":{"type":["object","null"]}},"required":["path","create"],"additionalProperties":false})
}

fn sketch_offset_schema() -> Value {
    json!({"type":"object","properties":{"path":{"type":"string"},"offset":{"type":"object","required":["document_id","revision","source_sketch_id","curve_ids","distance","side","name"],"properties":{"document_id":{"type":"string"},"revision":{"type":"string"},"source_sketch_id":{"type":"string"},"curve_ids":{"type":"array","minItems":1,"maxItems":256,"uniqueItems":true,"items":{"type":"string"}},"distance":{"type":"string","description":"Constant positive length with explicit units, e.g. 3 mm; side is separate"},"side":{"type":"string","enum":["outward","inward"]},"name":{"type":"string","minLength":1}},"additionalProperties":false},"history":{"type":["object","null"]}},"required":["path","offset"],"additionalProperties":false})
}

fn sketch_create_schema() -> Value {
    json!({"type":"object","properties":{"path":{"type":"string"},"create":{"type":"object","required":["document_id","revision","sketch_id","feature_id","name"],"oneOf":[{"required":["plane"]},{"required":["datum_plane"]}],"properties":{"document_id":{"type":"string"},"revision":{"type":"string"},"sketch_id":{"type":"string"},"feature_id":{"type":"string"},"name":{"type":"string","minLength":1},"plane":{"type":"string","enum":["XY","XZ","YZ"]},"datum_plane":{"type":"string","description":"Existing admitted datum feature_id from inspect_sketch_creation; do not submit a cached frame"}},"additionalProperties":false},"history":{"type":["object","null"]}},"required":["path","create"],"additionalProperties":false})
}

fn sketch_curve_edit_schema() -> Value {
    json!({"type":"object","properties":{"path":{"type":"string"},"query":{"type":"object","properties":{"document_id":{"type":"string"},"revision":{"type":"string"},"sketch_id":{"type":"string"},"target_id":{"type":"string"},"cutter_id":{"type":"string"},"mode":{"enum":["trim","extend"]},"end":{"enum":["start","end"]}},"required":["document_id","revision","sketch_id","target_id","cutter_id","mode","end"],"additionalProperties":false}},"required":["path","query"],"additionalProperties":false})
}

fn sketch_edit_schema() -> Value {
    let forms = [
        ("point", vec!["id", "x", "y"], vec!["create"]),
        ("line", vec!["id", "start", "end"], vec!["construction"]),
        (
            "rectangle",
            vec!["id", "x1", "y1", "x2", "y2"],
            vec!["construction"],
        ),
        (
            "circle",
            vec!["id", "center", "radius"],
            vec!["construction", "create"],
        ),
        (
            "ellipse",
            vec!["id", "center", "major_radius", "minor_radius", "axis_angle"],
            vec!["construction", "create"],
        ),
        (
            "ellipse_axes",
            vec![
                "id",
                "center_x",
                "center_y",
                "major_x",
                "major_y",
                "through_x",
                "through_y",
            ],
            vec!["construction"],
        ),
        ("construction", vec!["id"], vec!["construction"]),
        ("horizontal", vec!["id", "line"], vec![]),
        ("vertical", vec!["id", "line"], vec![]),
        ("coincident", vec!["id", "a", "b"], vec![]),
        ("distance", vec!["id", "a", "b", "expr"], vec![]),
        ("radius", vec!["id", "target", "expr"], vec![]),
        ("diameter", vec!["id", "target", "expr"], vec![]),
        ("tangent", vec!["id", "line", "curve"], vec![]),
        ("parallel", vec!["id", "a", "b"], vec![]),
        ("perpendicular", vec!["id", "a", "b"], vec![]),
        ("equal_length", vec!["id", "a", "b"], vec![]),
        ("equal_radius", vec!["id", "a", "b"], vec![]),
        ("point_on_line", vec!["id", "point", "line"], vec![]),
        ("midpoint", vec!["id", "point", "line"], vec![]),
        ("symmetric", vec!["id", "a", "b", "line"], vec![]),
        ("angle", vec!["id", "a", "b", "expr"], vec![]),
        ("round_corner", vec!["id", "corner", "radius"], vec![]),
        ("release_arc", vec!["id"], vec![]),
        ("remove_constraint", vec!["id"], vec![]),
    ];
    let mut operations: Vec<Value> = forms.into_iter().map(|(operation, strings, booleans)| {
        let mut properties=serde_json::Map::new();properties.insert("operation".into(),json!({"const":operation}));
        let mut required=vec!["operation"];
        for field in strings { properties.insert(field.into(),json!({"type":"string"}));required.push(field); }
        for field in booleans { properties.insert(field.into(),json!({"type":"boolean"}));required.push(field); }
        json!({"type":"object","properties":properties,"required":required,"additionalProperties":false})
    }).collect();
    let mut arc = json!({"type":"object","properties":{"operation":{"const":"arc"},"clockwise":{"type":"boolean"},"close_sector":{"type":"boolean"},"construction":{"type":"boolean"},
        "start_point":{"type":"string","description":"Existing point of this sketch to start from, instead of start_x/start_y. The arc then shares it with the curve that ends there."},
        "follow_ends":{"type":"boolean","description":"Store no angles, so that constraints such as tangent can turn the arc. Default false: the arc keeps its angles."},
        "end_point":{"type":"string","description":"Existing point on the arc to end at, instead of end_direction_x/end_direction_y."}},
        "required":["operation","id","center_x","center_y","clockwise","close_sector","construction"],
        "allOf":[{"oneOf":[{"required":["start_x","start_y"]},{"required":["start_point"]}]},{"oneOf":[{"required":["end_direction_x","end_direction_y"]},{"required":["end_point"]}]}],
        "additionalProperties":false});
    for field in [
        "id",
        "center_x",
        "center_y",
        "start_x",
        "start_y",
        "end_direction_x",
        "end_direction_y",
    ] {
        arc["properties"][field] = json!({"type":"string"});
    }
    operations.push(arc);
    operations.push(json!({"type":"object","properties":{"operation":{"const":"curve_edit"},"target_id":{"type":"string"},"cutter_id":{"type":"string"},"mode":{"enum":["trim","extend"]},"end":{"enum":["start","end"]},"new_point_id":{"type":"string"},"intersection_index":{"type":"integer","minimum":0},"remove_constraints":{"type":"array","maxItems":62,"uniqueItems":true,"items":{"type":"string"}}},"required":["operation","target_id","cutter_id","mode","end","new_point_id","intersection_index"],"additionalProperties":false}));
    json!({"type":"object","properties":{"path":{"type":"string"},"edit":{"type":"object","properties":{"document_id":{"type":"string","description":"Required for datum-plane edits or arc/ellipse_axes/curve_edit/round_corner/release_arc forms; match inspect_sketches.document_id"},"revision":{"type":"string"},"sketch_id":{"type":"string"},"operations":{"type":"array","minItems":1,"maxItems":64,"items":{"oneOf":operations}}},"required":["revision","sketch_id","operations"],"additionalProperties":false},"history":{"type":["object","null"]}},"required":["path","edit"],"additionalProperties":false})
}

#[cfg(test)]
pub fn delegated_agent_methods() -> Vec<(&'static str, &'static str)> {
    tools()
        .into_iter()
        .filter_map(|tool| match tool.handler {
            Handler::Agent(method) => Some((tool.name, method)),
            _ => None,
        })
        .collect()
}

/// Handle one MCP message.  Returns `None` for notifications.
pub fn handle_mcp_message(message: &Value, host: &PluginHost) -> Option<Value> {
    let id = message.get("id").cloned()?;
    let method = message
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let params = message.get("params").cloned().unwrap_or(Value::Null);
    let outcome = match method {
        "initialize" => Ok(initialize(&params)),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({
            "tools": tools().iter().map(|tool| json!({
                "name": tool.name,
                "description": tool.description,
                "inputSchema": (tool.schema)(),
            })).collect::<Vec<_>>()
        })),
        "tools/call" => call_tool(&params, host),
        "resources/list" => Ok(json!({
            "resources": [
                { "uri": PATCH_SCHEMA_URI, "name": "DesignPatch JSON Schema",
                  "mimeType": "application/schema+json" },
                { "uri": GUIDE_URI, "name": "Structural patch authoring guide",
                  "mimeType": "text/markdown" }
            ]
        })),
        "resources/read" => read_resource(&params),
        other => Err((-32601, format!("method not found: {other}"))),
    };
    Some(match outcome {
        Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
        Err((code, message)) => {
            json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
        }
    })
}

fn initialize(params: &Value) -> Value {
    let requested = params
        .get("protocolVersion")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let version = SUPPORTED_PROTOCOL_VERSIONS
        .iter()
        .find(|version| **version == requested)
        .copied()
        .unwrap_or(SUPPORTED_PROTOCOL_VERSIONS[0]);
    json!({
        "protocolVersion": version,
        "capabilities": { "tools": { "listChanged": false }, "resources": { "listChanged": false } },
        "serverInfo": { "name": "musubicad", "version": env!("CARGO_PKG_VERSION") },
        "instructions": INSTRUCTIONS,
    })
}

fn read_resource(params: &Value) -> std::result::Result<Value, (i32, String)> {
    let uri = params
        .get("uri")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let (mime, text) = match uri {
        PATCH_SCHEMA_URI => ("application/schema+json", PATCH_SCHEMA),
        GUIDE_URI => ("text/markdown", GUIDE),
        other => return Err((-32602, format!("unknown resource: {other}"))),
    };
    Ok(json!({ "contents": [{ "uri": uri, "mimeType": mime, "text": text }] }))
}

fn call_tool(params: &Value, host: &PluginHost) -> std::result::Result<Value, (i32, String)> {
    let name = params
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let arguments = params
        .get("arguments")
        .cloned()
        .unwrap_or_else(|| Value::Object(Map::new()));
    let tool = tools()
        .into_iter()
        .find(|tool| tool.name == name)
        .ok_or_else(|| (-32602, format!("unknown tool: {name}")))?;
    let result = match tool.handler {
        Handler::Agent(method) => {
            let request = JsonRpcRequest {
                jsonrpc: "2.0".into(),
                id: json!(1),
                method: method.into(),
                params: arguments,
            };
            let response = handle_agent_request_with_plugins(&request, host);
            match (response.result, response.error) {
                (Some(result), _) => Ok(result),
                (None, Some(error)) if error.code == -32602 => {
                    return Err((-32602, error.message));
                }
                (None, Some(error)) => Err(error.message),
                (None, None) => Err("empty response".to_string()),
            }
        }
        Handler::Review => review(&arguments).map_err(|error| error.to_string()),
        Handler::Authoring => authoring(&arguments).map_err(|error| error.to_string()),
        Handler::Preview => return Ok(preview_result(&arguments)),
        Handler::ImportStep => {
            serde_json::from_value::<crate::import::ImportStepRequest>(arguments)
                .map_err(|error| format!("invalid arguments: {error}"))
                .and_then(|request| {
                    crate::import::import_step(&request)
                        .and_then(|summary| Ok(serde_json::to_value(summary)?))
                        .map_err(|error| error.to_string())
                })
        }
    };
    Ok(tool_result(result))
}

/// Preview as MCP image content plus a text summary, or `isError`.
fn preview_result(arguments: &Value) -> Value {
    let outcome = serde_json::from_value::<crate::preview::PreviewParams>(arguments.clone())
        .map_err(|error| format!("invalid arguments: {error}"))
        .and_then(|params| {
            crate::preview::preview_document(&params).map_err(|error| error.to_string())
        });
    match outcome {
        Ok((png, summary)) => {
            use base64::Engine as _;
            let structured = serde_json::to_value(&summary).unwrap_or(Value::Null);
            json!({
                "content": [
                    {
                        "type": "image",
                        "data": base64::engine::general_purpose::STANDARD.encode(png),
                        "mimeType": "image/png"
                    },
                    { "type": "text", "text": serde_json::to_string_pretty(&structured).unwrap_or_default() }
                ],
                "structuredContent": structured,
                "isError": false
            })
        }
        Err(message) => tool_result(Err(message)),
    }
}

/// Wrap a tool outcome: structured JSON plus a text copy, or `isError`.
fn tool_result(result: std::result::Result<Value, String>) -> Value {
    match result {
        Ok(value) => {
            let text = serde_json::to_string_pretty(&value).unwrap_or_default();
            let structured = if value.is_object() {
                value
            } else {
                json!({ "result": value })
            };
            json!({
                "content": [{ "type": "text", "text": text }],
                "structuredContent": structured,
                "isError": false
            })
        }
        Err(message) => json!({
            "content": [{ "type": "text", "text": message }],
            "isError": true
        }),
    }
}

fn string_arg<'a>(arguments: &'a Value, key: &str) -> Result<&'a str> {
    arguments
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| OpenCadError::validation(format!("missing string argument '{key}'")))
}

fn authoring(arguments: &Value) -> Result<Value> {
    let doc = read_ocad(string_arg(arguments, "path")?)?;
    let patch = authoring_patch(&document_design_state(&doc))?;
    Ok(json!({ "patch": serde_json::to_value(patch)? }))
}

fn review(arguments: &Value) -> Result<Value> {
    let path = string_arg(arguments, "path")?;
    let output_dir = string_arg(arguments, "output_dir")?;
    let patch = arguments
        .get("patch")
        .ok_or_else(|| OpenCadError::validation("missing argument 'patch'"))?;
    // Validate the patch shape before touching the file system.
    let patch: opencad_ai::DesignPatch = serde_json::from_value(patch.clone())
        .map_err(|error| OpenCadError::validation(format!("invalid patch: {error}")))?;
    std::fs::create_dir_all(output_dir)
        .map_err(|error| OpenCadError::Other(format!("cannot create '{output_dir}': {error}")))?;
    let patch_path = Path::new(output_dir).join("patch.json");
    std::fs::write(&patch_path, serde_json::to_vec_pretty(&patch)?)
        .map_err(|error| OpenCadError::Other(format!("cannot write patch: {error}")))?;
    let artifact = generate_review(&ReviewArgs {
        document_path: path.to_string(),
        patch_path: patch_path.to_string_lossy().to_string(),
        output_dir: output_dir.to_string(),
    })?;
    Ok(json!({
        "review_html": Path::new(output_dir).join("review.html").to_string_lossy(),
        "review": serde_json::to_value(&artifact)?,
    }))
}

/// Serve MCP over stdio until end of input.
pub fn serve_stdio() -> Result<()> {
    let host = PluginHost::with_builtins()?;
    let stdin = io::stdin();
    let mut stdout = io::stdout();
    for line in stdin.lock().lines() {
        let line =
            line.map_err(|error| OpenCadError::Other(format!("failed to read stdin: {error}")))?;
        if line.trim().is_empty() {
            continue;
        }
        let response = match serde_json::from_str::<Value>(&line) {
            Ok(message) => handle_mcp_message(&message, &host),
            Err(error) => Some(json!({
                "jsonrpc": "2.0", "id": null,
                "error": { "code": -32700, "message": format!("parse error: {error}") }
            })),
        };
        if let Some(response) = response {
            writeln!(stdout, "{response}")
                .and_then(|()| stdout.flush())
                .map_err(|error| OpenCadError::Other(format!("failed to write stdout: {error}")))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn host() -> PluginHost {
        PluginHost::with_builtins().expect("plugin host")
    }

    fn call(method: &str, params: Value) -> Value {
        handle_mcp_message(
            &json!({ "jsonrpc": "2.0", "id": 7, "method": method, "params": params }),
            &host(),
        )
        .expect("response")
    }

    fn bracket() -> String {
        concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/bracket.ocad.d").to_string()
    }

    #[test]
    fn initialize_negotiates_supported_versions() {
        let known = call("initialize", json!({ "protocolVersion": "2025-06-18" }));
        assert_eq!(known["result"]["protocolVersion"], "2025-06-18");
        assert_eq!(known["result"]["serverInfo"]["name"], "musubicad");
        let unknown = call("initialize", json!({ "protocolVersion": "1999-01-01" }));
        assert_eq!(
            unknown["result"]["protocolVersion"],
            SUPPORTED_PROTOCOL_VERSIONS[0]
        );
    }

    #[test]
    fn notifications_get_no_response_and_unknown_methods_error() {
        let notification = json!({ "jsonrpc": "2.0", "method": "notifications/initialized" });
        assert!(handle_mcp_message(&notification, &host()).is_none());
        assert_eq!(call("nope", json!({}))["error"]["code"], -32601);
        assert_eq!(
            call("tools/call", json!({ "name": "nope", "arguments": {} }))["error"]["code"],
            -32602
        );
    }

    #[test]
    fn every_tool_is_listed_with_an_object_schema() {
        let listed = call("tools/list", json!({}));
        let tools = listed["result"]["tools"].as_array().expect("tools");
        assert_eq!(tools.len(), 79);
        assert!(tools.iter().any(|tool| tool["name"] == "bom_document"));
        for tool in tools {
            assert_eq!(tool["inputSchema"]["type"], "object", "{}", tool["name"]);
            assert!(tool["description"]
                .as_str()
                .is_some_and(|text| !text.is_empty()));
        }
    }

    #[test]
    fn preview_returns_a_png_image_and_its_bounds() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/bracket.ocad.d");
        let response = call(
            "tools/call",
            json!({ "name": "preview_document", "arguments": { "path": path, "view": "top", "width": 120, "height": 90 } }),
        );
        let result = &response["result"];
        assert_eq!(result["isError"], false, "{response}");
        assert_eq!(result["content"][0]["type"], "image");
        assert_eq!(result["content"][0]["mimeType"], "image/png");
        use base64::Engine as _;
        let png = base64::engine::general_purpose::STANDARD
            .decode(result["content"][0]["data"].as_str().expect("data"))
            .expect("base64");
        assert_eq!(&png[1..4], b"PNG");
        assert_eq!(result["structuredContent"]["view"], "top");
        assert_eq!(result["content"][1]["type"], "text");

        let bad = call(
            "tools/call",
            json!({ "name": "preview_document", "arguments": { "path": path, "view": "bottom" } }),
        );
        assert_eq!(bad["result"]["isError"], true);
    }

    #[test]
    fn delegated_tools_map_to_real_agent_methods() {
        for (tool, method) in delegated_agent_methods() {
            let request = JsonRpcRequest {
                jsonrpc: "2.0".into(),
                id: json!(1),
                method: method.into(),
                params: json!({}),
            };
            let response = handle_agent_request_with_plugins(&request, &host());
            let error = response.error.map(|error| error.code);
            assert_ne!(
                error,
                Some(-32601),
                "{tool} -> {method} is not an Agent method"
            );
        }
    }

    #[test]
    fn dry_run_returns_structured_results_and_readable_failures() {
        let ok = call(
            "tools/call",
            json!({ "name": "patch_dry_run", "arguments": {
                "path": bracket(),
                "patch": { "operations": [
                    { "type": "add_parameter", "id": "param:rib", "name": "rib", "expr": "4 mm" }
                ] }
            } }),
        );
        assert_eq!(ok["result"]["isError"], false);
        assert!(ok["result"]["structuredContent"]["validation"].is_object());

        let failed = call(
            "tools/call",
            json!({ "name": "patch_dry_run", "arguments": {
                "path": bracket(),
                "patch": { "operations": [ { "type": "remove_parameter", "id": "param:thickness" } ] }
            } }),
        );
        let text = failed["result"].to_string();
        assert!(text.contains("cannot remove parameter"), "{text}");
    }

    #[test]
    fn resources_serve_the_schema_and_guide() {
        let listed = call("resources/list", json!({}));
        assert_eq!(listed["result"]["resources"].as_array().unwrap().len(), 2);
        let schema = call("resources/read", json!({ "uri": PATCH_SCHEMA_URI }));
        let text = schema["result"]["contents"][0]["text"].as_str().unwrap();
        let schema = serde_json::from_str::<Value>(text).expect("schema is JSON");
        assert!(
            schema["$defs"]["feature_definition"]["properties"]["type"]["enum"]
                .as_array()
                .expect("advertised feature types")
                .contains(&json!("body_boolean"))
        );
        assert!(schema["$defs"]["operation"]["properties"]["type"]["enum"]
            .as_array()
            .expect("operation types")
            .contains(&json!("add_angular_dimension")));
        let guide = call("resources/read", json!({ "uri": GUIDE_URI }));
        assert!(guide["result"]["contents"][0]["text"]
            .as_str()
            .unwrap()
            .contains("add_feature"));
        assert_eq!(
            call("resources/read", json!({ "uri": "musubicad://nope" }))["error"]["code"],
            -32602
        );
    }

    #[test]
    fn new_document_derives_an_id_and_matches_the_agent_route() {
        let dir = tempfile::tempdir().unwrap();
        let at = |name: &str| dir.path().join(name).to_string_lossy().into_owned();
        let arguments = |path: &str| json!({ "path": path, "kind": "assembly", "name": "Arm 1" });
        let (by_mcp, by_agent) = (at("a.ocad.d"), at("b.ocad"));
        let result = call(
            "tools/call",
            json!({ "name": "new_document", "arguments": arguments(&by_mcp) }),
        );
        assert_ne!(result["result"]["isError"], true, "{result}");
        let request: JsonRpcRequest = serde_json::from_value(json!({
            "jsonrpc": "2.0", "id": 1, "method": "opencad.new_document",
            "params": arguments(&by_agent)
        }))
        .unwrap();
        let response = crate::agent::handle_agent_request(&request);
        assert_eq!(response.result.unwrap()["document_id"], "doc:arm_1");
        assert_eq!(read_ocad(&by_mcp).unwrap(), read_ocad(&by_agent).unwrap());
    }

    #[test]
    fn new_document_refuses_to_overwrite() {
        let result = call(
            "tools/call",
            json!({ "name": "new_document", "arguments": {
                "path": bracket(), "kind": "part", "document_id": "doc:x", "name": "X"
            } }),
        );
        assert_eq!(result["result"]["isError"], true);
        assert!(result["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("never overwrites"));
    }
}
