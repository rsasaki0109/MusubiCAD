# Agent API

MusubiCAD exposes a JSON-RPC 2.0 API for AI agents and automation tools.

Transport: **stdio** via `musubicad agent`. No network server is started by default.

## Invocation

```bash
echo '{"jsonrpc":"2.0","id":1,"method":"opencad.inspect","params":{"path":"bracket.ocad.d"}}' \
  | musubicad agent
```

## Methods

### In-memory (no file I/O)

| Method | Params | Result |
|---|---|---|
| `opencad.patch_dry_run` | `{ parameters, feature_nodes, semantic_refs?, assembly?, drawing?, patch }` | `{ validation, diff, impact }` |
| `opencad.patch_apply` | `{ parameters, feature_nodes, semantic_refs?, assembly?, drawing?, patch }` | `{ parameters, feature_nodes, semantic_refs, assembly?, drawing?, diff, impact }` |
| `opencad.diff` | `{ before, after }` (each may include `semantic_refs`, `assembly`, `drawing`) | `DesignDiff` |
| `opencad.regen` | `{ parameters, sketches, feature_graph, feature_nodes }` | `RegenResult` |
| `opencad.query` | `{ parameters, feature_nodes, feature_graph?, assembly?, drawing?, query }` | `QueryResult` |
| `opencad.explain` | `{ parameters, feature_nodes, feature_graph?, sketch_count?, document_name? }` | `DesignExplanation` |

### Document (`.ocad` / `.ocad.d`)

| Method | Params | Result |
|---|---|---|
| `opencad.inspect` | `{ path }` | document summary |
| `opencad.validate` | `{ path }` | `{ valid, path, warnings }`; see [Under-constrained sketches](#under-constrained-sketches) |
| `opencad.patch_dry_run_document` | `{ path, patch, verify? }` | `{ validation, diff, impact, verification? }` |
| `opencad.patch_apply_document` | `{ path, patch, history?, verify? }` | `{ patched, history, can_undo, can_redo, warnings, verification? }` |
| `opencad.history_undo_document` | `{ path, history }` | `{ history, can_undo, can_redo }` |
| `opencad.history_redo_document` | `{ path, history }` | `{ history, can_undo, can_redo }` |
| `opencad.regen_document` | `{ path }` | `RegenResult` |
| `opencad.inspect_regeneration_document` | `{ path }` | `RegenInspectionResult`; see [Intent inspector](#intent-inspector-inspect_parameter--inspect_reference) |
| `opencad.export` | `{ path, output }` | `ExportSummary` |
| `opencad.reach_document` | `{ path, tool, point_m?, target_m?, tolerance_m?, gif?, frames_per_move?, …gif options }` | `musubicad reach` summary: `workspace` (mm), `target` (`reachable`, `gap_mm`, joint values, `pose`) |
| `opencad.animate_joints_document` | `{ path, output, poses?: ["shoulder=60deg,…"], frames_per_move?, view?, style?, width?, height?, aspect?, fps?, caption? }` | `{ output, frames, frames_per_second, width_px, height_px, view, keyframes, joints }` |
| `opencad.animate_sweep_document` | `{ path, output, param, from: "32mm", to: "64mm", steps?, …gif options }` | `{ output, parameter, original_expr, samples: [{ expr, size_mm, triangles }], frames, … }` |
| `opencad.preview_document` | `{ path, view?, width?, height?, style?, compare_to? }` | `{ view, width, height, triangles, bounds_mm, objects, material?, png_base64 }` (GPU-free, [ADR-031](../adr/ADR-031-gpu-free-preview.md); `compare_to` names a base version of the same part and adds `material: { base, unchanged_mm3, added_mm3, removed_mm3 }`, [ADR-115](../adr/ADR-115-material-comparison-preview.md)) |
| `opencad.diff_document` | `{ before, after? \| patch?, geometry? }` | `DesignDiff` |
| `opencad.query_document` | `{ path, query }` | `QueryResult` |
| `opencad.pick_document` | `{ path, x, y, width?, height? }` | `PickSummary` |
| `opencad.explain_document` | `{ path }` | `DesignExplanation` |

Patch application is atomic across parameters, feature nodes, semantic
references, assembly state, and drawing state. The in-memory `patch_apply`
path and the document patch path stage a candidate state and commit it only
after every operation validates; a later operation failure cannot retain an
earlier operation's mutation.

### Geometry verification

Validation alone cannot tell whether a patch still produces a solid: a bore
widened past its boss is a valid parameter edit that leaves no geometry. The
document patch methods therefore regenerate the document before and after the
patch (with `verify`, default `true`) and report a `verification` object:

```json
{
  "passed": true,
  "diff": { "summary": "param:bore_diameter: 18 mm -> 8 mm",
            "geometry": { "mass_before": 0.156000217928, "mass_after": 0.163719110838, "...": "..." } },
  "geometry": { "before_bounds_m": [[0, 0, 0], [0.096, 0.072, 0.014]], "after_bounds_m": "...",
                "before_triangles": 1592, "after_triangles": 1592,
                "before_interference_count": null, "after_interference_count": null },
  "expected_effects": [{ "effect": { "type": "mass_delta_kg", "min": 0.0, "max": 1.0 },
                         "passed": true, "message": "mass delta is 0.00771889291 kg" }]
}
```

`passed` is `true` only when the patched document regenerates, its required
assertions hold, and every declared `expected_effects` entry passed. When
verification cannot complete, the object is `{ "passed": false, "error": "..." }`
and the error names the failing feature, for example
`patched document does not regenerate: feature 'feature:bearing_bore': OCCT error: ...`.
When a patched part does not regenerate, the object also carries
`regeneration_failure`, the same
[`RegenerationFailure`](change-impact-and-regeneration-trace.md#regenerationfailure)
that `opencad.inspect_regeneration_document` returns: the failing stage and
node, the features it blocks, those that completed, and
`upstream_body_feature`. It is absent when the failure lies elsewhere (an
invalid patch or a violated assertion) and for assembly and drawing documents.
The rejection message from `patch_apply_document` and `musubicad patch` ends
with `; blocks <features>` when the failure blocks any.
A document that did not regenerate before the patch is reported in
`geometry.before_regen_error` rather than rejected, so a patch can repair it.

- `patch_dry_run_document` adds `verification` only when validation reports no
  errors. It never writes.
- `patch_apply_document` refuses a patch whose verification did not pass and
  leaves the document unchanged (`-32000`, message starting
  `patch rejected; the document was not changed:`). On success it returns the
  same `verification` evidence.
- `verify: false` skips the geometry gate for staged authoring steps that are
  known not to regenerate yet. Validation still runs.

Verification needs no GPU. It uses the same evidence as `musubicad review`
without rendering images.

For optimistic concurrency, a patch may include a complete-state revision
precondition. The digest covers the canonical serialized patchable state, not
B-Rep or mesh caches:

```json
{
  "type": "revision_equals",
  "algorithm": "sha256",
  "version": "musubicad.design-state.v2",
  "digest": "<64 lowercase hexadecimal characters>"
}
```

| `version` | Covers | Accepted for |
|---|---|---|
| `musubicad.design-state.v2` (current) | parameters, feature nodes, semantic references, optional assembly/drawing, sketches, and design assertions | every patch |
| `musubicad.design-state.v1` (legacy, ADR-008) | parameters, feature nodes, semantic references, optional assembly/drawing | value-edit patches only; a structural patch guarded by v1 is rejected as too weak |

`algorithm` and `version` are validated explicitly. A stale digest is rejected
before mutation with the same deterministic validation error from dry-run,
in-memory apply, file apply, and Agent API paths. Rust callers can calculate
the current value with `opencad_ai::design_state_revision`, a specific version
with `design_state_revision_for_version`, or attach one with
`PatchPrecondition::revision_equals`. Document-backed paths build the state
with `opencad_file::document_design_state`, so v2 digests include the
document's sketches and assertions. In-memory `opencad.patch_*` requests do not
transport sketches or assertions, so their v2 digests cover empty collections.

The history methods accept and return the serialized `history` value produced
by a prior backend edit. Clients must treat it as opaque and pass it back
unchanged; `can_undo` and `can_redo` are the only capability values needed for
toolbar state. History snapshots are held outside the `.ocad` schema and
contain only complete `OcadDocument` source states, never viewport, camera,
selection, B-Rep, or mesh state. A stale document is rejected before either
the document or history value is changed.

Dry-run and apply share the validated candidate builder. Rust callers that
need the same contract can use
`opencad_ai::build_patch_candidate(&DesignState, &DesignPatch)`; it clones the
Design Graph, applies all operations, validates the final structural state,
and evaluates the resulting parameter graph before returning the candidate. Assembly operations require an assembly
model and drawing operations require a drawing model; missing context is a
deterministic validation error in both paths.

`impact` uses the shared `ChangeImpact` DTO documented in
[Change impact and regeneration trace](change-impact-and-regeneration-trace.md).
Document dry-run predicts the exact dependency-propagated Feature Graph suffix.
`RegenResult.trace` uses the same serializable `RegenerationTrace` returned by
Desktop regeneration.

Rust callers that must validate a part regeneration in the same boundary can
use `opencad_desktop::apply_patch_and_regenerate`. The command-layer helper runs the patch and
regeneration against a cloned candidate and swaps the candidate into the
document only after successful regeneration. B-Rep and mesh outputs remain
disposable and are never serialized. The API accepts part documents; assembly
and drawing regeneration continue through their specialized pipelines.

### Query kinds (`query.kind`)

| kind | Description |
|---|---|
| `list_parameters` | All parameters with evaluated values |
| `get_parameter` | Single parameter (`id`) |
| `list_features` | All features (id, name, type) |
| `get_feature` | Single feature with full definition (`id`) |
| `feature_order` | Topological regeneration order |
| `list_sketches` | All sketches (id, name, entity/constraint counts) |
| `get_sketch` | Full sketch definition (`id`) |
| `list_sketch_constraints` | Constraints in a sketch (`sketch_id`) |
| `list_sketch_entities` | Entities in a sketch (`sketch_id`) |
| `feature_dependencies` | All feature dependency edges |
| `get_feature_dependencies` | Upstream/downstream features (`id`) |
| `parameter_dependencies` | All parameter dependency edges |
| `get_parameter_dependencies` | Upstream/downstream parameters (`id`) |
| `list_overlay_lines` | Pickable sketch overlay segments (`line_index`, `sketch_id`, `entity_id`) |
| `list_face_groups` | Tessellated solid face groups with inferred feature/topo refs |
| `list_semantic_refs` | Persisted `TopoRef` entries from `semantic_refs.json` |
| `get_semantic_ref` | Single persisted `TopoRef` (`ref_id`) |
| `list_assembly_instances` | Placed assembly instances (requires `assembly` context) |
| `get_assembly_instance` | Single assembly instance (`id`) |
| `list_assembly_mates` | Assembly mate constraints |
| `list_connectors` | Named connector frames on instances |
| `list_drawing_sheets` | Drawing sheets (requires `drawing` context) |
| `get_drawing_sheet` | Single drawing sheet (`id`) |
| `list_drawing_views` | Views on a sheet (`sheet_id`) |
| `get_drawing_view` | Single drawing view (`sheet_id`, `view_id`) |
| `inspect_parameter` | What drives a parameter and what an edit to it changes (`id`); see below |
| `inspect_reference` | A semantic reference's origin and consumers (`ref_id`); see below |

Semantic-reference query results preserve the persisted `TopoRef.ref_id` as the
identity key. Kernel face/edge IDs are regeneration hints; fallback matching
uses the unit-labelled `TopoRefTolerancePolicy` documented in
[`docs/api/topo-ref.md`](topo-ref.md).

Assembly query kinds require an `assembly` field in in-memory `opencad.query`, or an assembly document path in `opencad.query_document`.

Drawing query kinds require a `drawing` field in in-memory `opencad.query`, or a drawing document path in `opencad.query_document`. Drawing patches support `set_drawing_view_scale` and `set_drawing_view_origin`; origins use meters through `origin_on_sheet_m`.

`list_overlay_lines` and `list_face_groups` require document tessellation. Use `opencad.query_document` (or pass a `scene` context to in-memory `opencad.query`).

### Intent inspector (`inspect_parameter` / `inspect_reference`)

MCAD-P6-006. Both queries read the Design Graph only; they never run the
geometry kernel. Lists are sorted, and feature lists follow recompute order.

`inspect_parameter` returns `parameter_intent` with:

- `parameter`: id, name, expression, and evaluated `value_m`;
- `driven_by` / `drives_parameters`: parameters upstream and downstream of
  it, transitively;
- `sketches`: sketches naming it or a parameter it drives;
- `directly_affected_features` / `predicted_dirty_features`: the same
  prediction as a patch preview's change impact;
- `assertions`: `parameter_range` assertions on the affected parameters,
  plus mass, bounding-box, and body-count assertions when any feature would
  regenerate.

`inspect_reference` returns `reference_intent` with:

- `reference`: the persisted `TopoRef` (creator and role);
- `consuming_features` and `consuming_mates`;
- `predicted_dirty_features`;
- `required_reference` assertions on it.

In-memory `opencad.query` accepts an optional `assertions` array.
`opencad.query_document` reads assertions from the document.
The CLI equivalent is `musubicad intent <path> <param:...|ref:...> [--json]`.

`opencad.inspect_regeneration_document` answers "where does this part stop
regenerating?". Unlike the two queries it runs the geometry kernel, on an
in-memory copy; the document is never written, and a failing regeneration is
a result rather than an error. It returns `RegenInspectionResult`:

- `status`: `regenerated` or `failed`;
- `failure`: the `RegenerationFailure` (first failing stage and node, error,
  completed, blocked, and not-reached features); see
  [`RegenerationFailure`](change-impact-and-regeneration-trace.md#regenerationfailure);
- `body_feature`, `volume_m3`, `mass_kg` (at `density_kg_per_m3`): the final
  body on success, or the body the failing feature was building on;
- `warnings`: `cut_removes_nothing` for each active cut that leaves the volume of its
  body unchanged, within a share of 1e-10, and `copy_removes_nothing` for a cut pattern
  of which some copies do not reach the body.
  Absent when there are none.

Only part documents are accepted. The CLI equivalent is
`musubicad intent <path> regen [--json]`, and the MCP tool is
`inspect_regeneration`. [Inspect and repair a failed
regeneration](../examples/inspect-and-repair.md) walks through it on the
flagship.

### `PickSummary`

Headless GPU pick at viewport pixel coordinates (same default camera as `musubicad mesh --render`).

```json
{
  "x": 256.0,
  "y": 256.0,
  "width": 512,
  "height": 512,
  "overlay_line_count": 8,
  "triangle_count": 248,
  "selection": {
    "kind": "solid_triangle",
    "triangle_index": 42,
    "vertices_m": [[0.04, 0.003, 0.02], [0.04, 0.003, -0.02], [-0.04, 0.003, -0.02]],
    "face_group_index": 3,
    "face_role": "top",
    "face_normal_m": [0.0, 0.0, 1.0],
    "face_centroid_m": [0.04, 0.03, 0.006],
    "inferred_feature_id": "feature:extrude_base",
    "inferred_topo_ref_id": "ref:face:extrude_base_top"
  }
}
```

Selection kinds: `none`, `sketch_line`, `solid_triangle`.

`sketch_line` includes `sketch_id`, `entity_id`, and optional `segment_index` (circle tessellation chords).

`solid_triangle` includes `face_group_index`, `face_role`, `face_normal_m`, `face_centroid_m`, `kernel_face_id` (OCCT B-Rep face ID when tessellated via OCCT), and inferred `inferred_feature_id` / `inferred_topo_ref_id`. When `kernel_face_id` is present, `inferred_topo_ref_id` uses `ref:face:kernel_{id}`.

### `list_overlay_lines` / `list_face_groups`

Enumerate pick targets without a pixel coordinate (same tessellation as `musubicad pick`).

Persisted face references live in `graph/semantic_refs.json`. Sync them after regeneration:

```bash
musubicad regen bracket.ocad.d --sync-topo-refs
```

```json
{ "kind": "overlay_lines", "items": [
  { "line_index": 0, "sketch_id": "sketch:base", "entity_id": "ent:e0", "entity_kind": "line",
    "construction": false, "start_m": [0.0, 0.0, 0.0], "end_m": [0.08, 0.0, 0.0] }
]}
```

```json
{ "kind": "face_groups", "items": [
  { "face_group_index": 3, "face_role": "top", "triangle_count": 48,
    "face_normal_m": [0.0, 0.0, 1.0], "face_centroid_m": [0.0, 0.0, 0.006],
    "kernel_face_id": 18446744073709551615,
    "inferred_feature_id": "feature:extrude_base", "inferred_topo_ref_id": "ref:face:kernel_18446744073709551615" }
]}
```

### `DesignExplanation`

```json
{
  "summary": "Bracket with Hole: 7 parameters, 4 features, 2 sketches. ...",
  "document_name": "Bracket with Hole",
  "parameter_count": 7,
  "feature_count": 4,
  "sketch_count": 2,
  "parameters": [{ "id": "param:width", "name": "width", "expr": "80 mm", "value_m": 0.08 }],
  "features": [{ "id": "feature:extrude_base", "name": "Extrude Base", "feature_type": "extrude", "suppressed": false }],
  "feature_order": ["feature:sketch_base", "feature:extrude_base", "feature:sketch_hole", "feature:hole_mount"]
}
```

### `ExportSummary`

```json
{
  "format": "stl",
  "triangles": 248,
  "output": "bracket.stl"
}
```

The output extension selects the format:

| Extension | Format | Source |
|---|---|---|
| `.stl` | Binary STL mesh | Part or assembly |
| `.step` / `.stp` | STEP (ISO 10303-21, AP214) B-rep in millimetres | Part (active body) or assembly (every placed instance, with mates solved) |
| `.svg` | Drawing sheet | Drawing |
| `.dxf` | Single-sheet UTF-8 mm drawing primitives, view scale applied; bytes summary | Drawing |
| `.pdf` | Multi-page vector drawing, fixed embedded font; summary includes pages/bytes | Drawing |

STEP output is deterministic: the header time stamp is fixed at
`1970-01-01T00:00:00` and the product is named `MusubiCAD`. For STEP,
`triangles` is `0` and `bytes` reports the file size:

```json
{ "format": "step", "triangles": 0, "output": "bracket.step", "bytes": 137102 }
```

### `RegenResult`

File-backed drawing regeneration also returns `drawing_dimensions`: sheet,
view and dimension IDs, `measured_length_m`, and `reference_provenance` for
semantic bindings. All sheets are validated before returning a result. These
measurements are runtime evidence and do not replace authored `edge_ref` values;
see [Drawing API](drawing.md#semantic-edge-dimensions-mcad-p10-003).

```json
{
  "kernel": "OCCT 8.0.0 (cadrum static)",
  "regenerated": ["feature:sketch_base", "feature:extrude_base"],
  "skipped_suppressed": [],
  "volume_m3": 2.832876111138442e-5,
  "mass_kg": 0.07648765500073794,
  "density_kg_per_m3": 2700.0,
  "trace": {
    "executed_nodes": ["feature:sketch_base", "feature:extrude_base"],
    "skipped_nodes": [],
    "solver_call_count": 1,
    "geometry_kernel_call_count": 3,
    "elapsed_time_ms": 2,
    "output_hashes_sha256": {},
    "trace_hash_sha256": "<sha256>"
  }
}
```

## Patch format

`DesignPatch` uses the same JSON shape as the CLI `patch` command:

```json
{
  "operations": [
    { "type": "set_parameter", "id": "param:width", "expr": "100 mm" },
    {
      "type": "set_feature_expr",
      "feature_id": "feature:extrude_base",
      "field": "length_expr",
      "expr": "thickness * 2"
    },
    {
      "type": "set_feature_expr",
      "feature_id": "feature:fillet_top",
      "field": "radius_expr",
      "expr": "fillet_radius * 2"
    },
    {
      "type": "set_feature_expr",
      "feature_id": "feature:hole_row",
      "field": "spacing_expr",
      "expr": "hole_pitch"
    },
    {
      "type": "assign_face_ref",
      "ref_id": "ref:face:bracket_top",
      "kernel_face_id": 0,
      "created_by": "feature:extrude_base",
      "role": "top",
      "normal_m": [0.0, 0.0, 1.0]
    }
  ]
}
```

`assign_face_ref` adds or updates an entry in `semantic_refs.json`. When `kernel_face_id` is `0`, the OCCT backend resolves the face by `role` and `created_by` after regeneration. Semantic diffs report `topo_ref_added`, `topo_ref_removed`, or `topo_ref_modified` changes.

### `set_feature_expr` fields

| field | Feature type | Resolved field |
|---|---|---|
| `length_expr` | `extrude`, `rib` | `extent.length` |
| `back_length_expr` | `extrude` with a `two_sided` extent | `extent.back_length` |
| `depth_expr` | `hole` | `depth` |
| `radius_expr` | `fillet` | `radius` |
| `distance_expr` | `chamfer` | `distance` |
| `spacing_expr` | `linear_pattern` | `spacing` |
| `thickness_expr` | `shell`, `rib` | `thickness` |
| `pitch_expr`, `height_expr` | `helix_sweep` | `pitch_m`, `height_m` |
| `base_thickness`, `rib_height` | `tapered_rib` | `base_thickness`, `height` |
| `revolve_angle` | `revolve` | `angle_rad` |
| `draft_angle` | `draft`, `cylindrical_draft`, `tapered_rib` | `angle` |

### `set_feature_ref` fields

| field | Feature type | Patched field |
|---|---|---|
| `plane_face_ref` | `mirror_pattern` | mirror plane face ref |
| `face_ref` | `hole` | target face ref |

```json
{
  "operations": [
    {
      "type": "assign_face_ref",
      "ref_id": "ref:face:bracket_top",
      "created_by": "feature:extrude_base",
      "role": "top"
    },
    {
      "type": "set_feature_ref",
      "feature_id": "feature:pin_mirror",
      "field": "plane_face_ref",
      "ref_id": "ref:face:bracket_top"
    }
  ]
}
```

See `examples/agent/plane_face_ref_patch.json`.

### Structural operations (ADR-013)

Structural operations create or remove Design Graph objects instead of editing
existing values. MCAD-P7-001 delivers parameters, design assertions,
sketches, features, semantic references, and assembly and drawing structure, so
a complete part, assembly, or drawing can be authored from an empty document of
its kind.

| type | fields | effect |
|---|---|---|
| `add_parameter` | `id`, `name`, `expr` | Create a parameter; dependency edges are derived from `expr` |
| `remove_parameter` | `id` | Remove a parameter and its dependency edges |
| `add_assertion` | `assertion` (the `graph/assertions.json` entry shape) | Create a design assertion |
| `remove_assertion` | `id` | Remove a design assertion |
| `add_sketch` | `id`, `name`, `workplane` | Create an empty sketch |
| `remove_sketch` | `id` | Remove a sketch no sketch feature uses |
| `add_sketch_entity` | `sketch_id`, `entity` (the `graph/sketches.json` entity shape) | Add a point, line, circle, arc, or rectangle |
| `remove_sketch_entity` | `sketch_id`, `entity_id` | Remove an entity nothing references |
| `add_sketch_constraint` | `sketch_id`, `constraint` (the `graph/sketches.json` constraint shape) | Add a sketch constraint |
| `remove_sketch_constraint` | `sketch_id`, `constraint_id` | Remove a sketch constraint |
| `add_feature` | `node` (the `graph/features.json` node shape), `position` | Create a feature in the display order |
| `remove_feature` | `id` | Remove a feature nothing consumes |
| `move_feature` | `id`, `position` | Move a feature in the display order |
| `set_feature_suppressed` | `id`, `suppressed` | Suppress or unsuppress a feature |
| `replace_feature_definition` | `id`, `definition` | Replace a definition with one of the same feature type |
| `add_semantic_ref` | `topo_ref` (the `graph/semantic_refs.json` entry shape) | Create a semantic topology reference |
| `remove_semantic_ref` | `ref_id` | Remove a semantic reference nothing consumes |
| `add_component` / `remove_component` | `component` / `id` | Add an assembly component, or remove one no instance or pattern uses |
| `add_instance` / `remove_instance` | `instance` / `id` | Add a placed instance, or remove one no mate or connector references |
| `add_mate` / `remove_mate` | `mate` / `id` | Add or remove an assembly mate; a mate a joint uses cannot be removed |
| `add_joint` / `set_joint` / `remove_joint` | `joint` / `joint` / `id` | Add, replace, or remove a robot joint over a mate: `revolute` (`lower_rad`, `upper_rad`, `effort_n_m`, `velocity_rad_s`), `continuous`, `prismatic` (`lower_m`, `upper_m`, `effort_n`, `velocity_m_s`), or `fixed` ([ADR-030](../adr/ADR-030-assembly-joints.md)) |
| `remove_connector` | `id` | Remove a connector no mate references by name (`add_connector` already existed) |
| `add_assembly_pattern` / `remove_assembly_pattern` | `pattern` / `id` | Add or remove an assembly pattern |
| `add_sheet` / `remove_sheet` | `sheet` / `id` | Add an empty sheet, or remove a sheet with the views and dimensions it owns |
| `add_drawing_view` / `remove_drawing_view` | `sheet_id`, `view` / `view_id` | Add a view, or remove one no dimension uses |
| `add_drawing_dimension` / `remove_drawing_dimension` | `sheet_id`, `dimension` / `id` | Add or remove a linear dimension |
| `add_attachment` / `remove_attachment` | `path`, `sha256`, `content_base64` / `path` | Add a STEP file under `imports/` (decoded bytes must match `sha256`), or remove one no imported solid uses |

An `imported_solid` feature places a STEP attachment as a fixed solid
([ADR-016](../adr/ADR-016-imported-step-solids.md)):

```json
{ "type": "imported_solid", "source": "imports/motor.step", "sha256": "<64 hex>",
  "transform": { "translation_m": [0.1, 0.0, 0.0], "rotation": [[1,0,0],[0,1,0],[0,0,1]] },
  "operation": "cut", "target_feature": "feature:plate" }
```

Regeneration verifies the attachment digest and fails closed on a mismatch.
The rotation must be proper and orthonormal within `1e-9`. `join` and `cut`
need `target_feature`. `musubicad import-step <doc> <file.step> --id <feature:id>
[--operation new_body|join|cut] [--target <feature:id>] [--translate-mm x,y,z]`
builds and applies this patch; it reuses an existing identical attachment.

A `shell` feature hollows a body to a uniform inward wall and removes the
listed faces to form openings
([ADR-017](../adr/ADR-017-shell-feature.md)):

```json
{ "type": "shell", "target_feature": "feature:box",
  "thickness": { "value_si": 0.002 }, "thickness_expr": "wall",
  "open_face_refs": ["ref:face:box_top"] }
```

- The thickness must be greater than `1e-6 m`.
- At least one open face is required. Each must be a unique, existing
  `ref:face:` reference.
- Every open face is resolved on the target body itself. If one does not
  resolve, regeneration fails; there is no role fallback.
- A wall that does not fit the part fails regeneration.
- An open face pierced by a through hole shells as well; the wall wraps the
  hole (ADR-020).
- After a shell, regeneration reports each opened face reference as
  `Consumed`, for example `ref:face:box_top Consumed opened by feature:shell`
  (ADR-019). A `required_reference` assertion on an opened face fails.

`examples/agent/add_shell_patch.json` authors a 60 × 40 × 20 mm enclosure
with 2 mm walls from an empty document.

A `loft` feature skins a solid through two or more closed section profiles
in order ([ADR-022](../adr/ADR-022-loft-feature.md)):

```json
{ "type": "loft", "operation": "new_body",
  "sections": [
    { "sketch_feature": "feature:sketch_base", "profile_ref": "sketch:base/profile:outer" },
    { "sketch_feature": "feature:sketch_top", "profile_ref": "sketch:top/profile:outer" } ] }
```

- Each section sits on its sketch's workplane. Use a custom workplane
  (origin, normal, x axis) to raise or tilt a section.
- `join` and `cut` need `target_feature`.
- Three or more sections give one smooth surface, which can fold when sections
  are out of order or unevenly spaced. A patch does not check this; the
  [reviewed loft workflow](loft-creation.md) does.
- `examples/agent/author_loft_frustum_patch.json` authors a square frustum.

A `sweep` feature moves a closed section along a path
([ADR-023](../adr/ADR-023-sweep-feature.md)):

```json
{ "type": "sweep", "sketch_feature": "feature:sketch_profile",
  "profile_ref": "sketch:profile/profile:outer",
  "path_sketch_feature": "feature:sketch_path", "operation": "new_body" }
```

- **Path.** The path sketch's lines and endpoint arcs must form one chain.
  An open path starts at the end nearest the section.
- **Section.** Place the section perpendicular to the path at that end. It
  keeps its orientation relative to the path plane's normal.
- **Refused shapes** ([ADR-126](../adr/ADR-126-refuse-unsound-sweeps.md)). The
  sweep fails to regenerate when the path has a sharp corner, does not reach the
  section's plane, bends too tightly for the section, or brings the sweep into
  contact with itself. Round corners with arcs. The
  [reviewed sweep workflow](sweep-creation.md) also compares the volume.
- **Example.** `examples/agent/author_sweep_elbow_patch.json` authors a pipe
  elbow.

A `helix_sweep` feature moves a closed section along a helix, for springs
and helical ribs ([ADR-025](../adr/ADR-025-helical-sweep.md)):

```json
{ "type": "helix_sweep", "sketch_feature": "feature:sketch_wire",
  "profile_ref": "sketch:wire/profile:outer",
  "axis_origin_m": [0, 0, 0], "axis_direction_m": [0, 0, 1],
  "pitch_m": 0.005, "pitch_expr": "pitch",
  "height_m": 0.02, "height_expr": "coil_height", "operation": "new_body" }
```

- **Radius.** The helix passes through the section's centre, so the coil
  radius is that centre's distance from the axis. Place the section on a
  plane containing the axis.
- **Turns.** `height / pitch`, at most 1000. The helix is right-handed.
- **Example.** `examples/agent/author_coil_spring_patch.json` authors a coil
  spring.

Assembly and drawing objects use the stored JSON shapes of
`graph/assemblies.json` and `graph/drawings.json`, with IDs under the
`component:`, `instance:`, `mate:`, `pattern:`, `sheet:`, `view:`, and `dim:`
prefixes. Instances must name existing components, dimensions must stay on a
view of their own sheet, views need a finite scale above zero, and the
existing mate, connector, and pattern validators run on the final model. The
document layer also runs the document-level validators (component
self-reference, view sources). An assembly or drawing document without a model
yet is patched as an empty model of its kind.

`position` is `{"at": "start"}`, `{"at": "end"}`, `{"after": "<feature id>"}`,
or `{"before": "<feature id>"}`, resolved against the order at that point in
the patch.

Rules shared by every structural operation:

- **Author-chosen IDs.** The patch names every new object. IDs match
  `<prefix>:[a-z0-9_]+(.[a-z0-9_]+)*`, at most 128 bytes (`param:`,
  `assertion:`, `sketch:`, `ent:`, `con:`, `feature:`). Semantic reference IDs
  keep their existing `ref:` form. Rectangle `corner_ids` and
  `edge_ids` follow the same rule and share the sketch's entity namespace. An
  existing ID, or one removed earlier in the same patch, is rejected.
  Parameter names must be unique expression identifiers.
- **Final-state validation.** Operations apply to one staged candidate.
  Structural sketch, feature, and reference operations are staged first, in
  patch order, followed by value edits, so a value edit may target an object
  the same patch creates. References are checked once, on the final state, so
  a patch may add objects that refer to each other in any order, or remove an
  object together with its consumers.
- **No cascading removal.** Removing a parameter whose name is still used fails
  and lists every dependent in sorted order (`assertion …`, `feature …`,
  `parameter …`, `sketch …`). Added `parameter_range` and `required_reference`
  assertions must name an existing parameter or semantic reference.
- **Sketch integrity.** In every sketch the patch touches, line endpoints and
  circle/arc centers must name point entities (or rectangle corners),
  constraints must name existing entities, dimensions must keep their
  constraint, every coordinate and constraint expression must use existing
  parameters, and a `face_ref` workplane must name an existing semantic
  reference. A sketch still used by a sketch feature cannot be removed.
- **Profiles stay consumable.** Every extrude, hole, and revolve whose sketch
  was touched must still resolve its `profile_ref` to a closed profile, using
  the same lookup as regeneration. Removing an edge of an extruded outline is
  therefore rejected at dry-run, before any kernel call.
- **Derived sketch data.** A touched sketch's `profiles` are re-detected from
  its entities and its `solve_state` is reset to `unknown`; regeneration solves
  it again. Custom workplanes must be finite, with normal and x axis at least
  `1e-9` long and perpendicular within `|cos| <= 1e-6` (dimensionless).
- **Derived Feature Graph.** `graph/features.json` edges and entries are
  never authored. They are derived from each definition's
  `sketch_feature`/`source_feature`/`target_feature` inputs, plus the creator
  of every consumed semantic reference (including a consumed sketch's
  `face_ref` workplane) when that creator is not already upstream. A patch is
  rejected when an input names an unknown feature, when dependencies form a
  cycle, or when the display order places a feature before one of its inputs.
  The persisted graph is re-derived only when a patch adds, removes, moves,
  suppresses, or replaces a feature, or adds or removes a semantic reference;
  value edits never rewrite it.
- **Features stay regenerable.** Added or replaced features must reference an
  existing sketch, existing semantic references, and existing parameters, and
  every extrude, hole, and revolve must resolve its `profile_ref` to a closed
  profile. Removing a feature or semantic reference that anything still
  consumes fails and lists every consumer. Feature operations need the
  authored display order, so in-memory `opencad.patch_*` requests without it
  are rejected.
- **Feature values.** Every patch, including value edits, rejects feature
  values regeneration cannot use, evaluated the way regeneration will
  (expression first, stored value otherwise):
  - extrude lengths, hole depths, fillet radii, chamfer distances, and
    pattern spacings below `1e-9 m`;
  - pattern counts of `0`;
  - zero or non-finite axes, directions, and plane normals;
  - revolve angles outside `(0, 2π]`;
  - invalid imported-solid placements.

  For example, setting `thickness` to `0 mm` fails at dry-run and names every
  affected feature. Suppressed features are skipped.
- <a id="under-constrained-sketches"></a>**Under-constrained sketches.** Dry-run adds a `sketch_under_constrained`
  warning, targeting the sketch ID, for a sketch that still has degrees of
  freedom after solving with the new parameter values. It checks only
  sketches the patch adds or edits, and sketches that use a parameter whose
  value changes.

  Warnings do not reject the patch. They flag geometry that can move or skew
  on a later edit: for example, a rectangle that only its side lengths
  constrain warns when `width` changes. Volume and mass checks can miss such
  a change, because a shifted profile may keep its volume.

  `opencad.patch_apply_document` returns the same warnings in `warnings`.
- **Sketches without a solution.** Regeneration fails with
  `sketch '<id>' cannot be solved: <reason>` when the constraints of a used
  sketch contradict each other or the solver does not converge
  ([ADR-134](../adr/ADR-134-unsolved-sketches-stop-regeneration.md)). Correct the
  size or remove the constraint that cannot hold.
  `opencad.validate` lists every under-constrained sketch in the document
  that has at least one dimension driven by a parameter. The CLI prints them
  to stderr as `warning: ...` for `patch` and `validate`; the exit code does
  not change.
- **Collapsed outlines.** `sketch '…' has no usable shape` means that only a flat
  outline or a line without length meets the sizes
  ([ADR-140](../adr/ADR-140-refuse-collapsed-outlines.md)). Change one of them.
- **Crossed outlines.** `sketch '…' has an outline that crosses itself` names the two
  lines or arcs that cross ([ADR-141](../adr/ADR-141-refuse-crossed-outlines.md)).
  Outlines of different features may cross, such as a hole over the edge.
- **More or less than one piece.** `Expected exactly one resulting Solid` ends with
  `no material would be left` or the number of separate pieces. Change the size or place
  of the cut or join.
- **Cuts that miss.** A verified patch adds a `cut_removes_nothing` warning, targeting
  the feature ID, for a hole or other cut that no longer changes the volume of its body:
  for example, a plate shrinks and leaves its hole outside. If only some copies of a cut
  pattern miss, `copy_removes_nothing` names them; copy 1 is the original. The patch is not rejected.
  The warning is in `verification.warnings`, and for `opencad.patch_apply_document` in
  `warnings` too. Cuts that already missed before the patch are not repeated;
  `opencad.inspect_regeneration_document` lists all of them.
  In an assembly, the same codes cover its placed parts, for example after a library
  override: the message names up to three instances, nested ones as
  `instance:outer/instance:inner`, and `target_id` is the first. `opencad.regen_document`
  lists all of them for a part or an assembly in `warnings`, which is absent when empty.
- **Limits.** A patch holds at most 10,000 operations.
- **Complete state required.** Structural operations run only through
  `build_patch_candidate` / `DesignPatch::apply_to_state` and the document,
  CLI, and Agent paths built on them. The legacy
  `DesignPatch::apply_to_document` rejects them.

```json
{
  "operations": [
    { "type": "add_parameter", "id": "param:rib_depth", "name": "rib_depth", "expr": "thickness * 2" },
    {
      "type": "add_assertion",
      "assertion": {
        "id": "assertion:rib_depth_range",
        "name": "Rib depth range",
        "severity": "required",
        "type": "parameter_range",
        "parameter_name": "rib_depth",
        "min_m": 0.004,
        "max_m": 0.02
      }
    }
  ]
}
```

See `examples/agent/add_rib_depth_patch.json`,
`examples/agent/add_boss_sketch_patch.json`, and
`examples/agent/add_top_fillet_feature_patch.json`. Parameter additions and
removals appear in semantic diffs as `parameter_changed` with an empty
`before` or `after`. Assertion changes appear as `assertion_added`,
`assertion_removed`, or `assertion_changed`, and in change impact as an
`assertion` input with no dirty Feature Graph nodes. Sketch changes appear as
`sketch_added`, `sketch_removed`, `sketch_entity_added`,
`sketch_entity_removed`, `sketch_constraint_added`, or
`sketch_constraint_removed`; change impact reports a `sketch` input and dirties
the consuming sketch feature and its downstream suffix. Feature additions,
removals, and replacements appear as `feature_added`, `feature_removed`, or
`feature_modified` and dirty the feature and its suffix in the derived
candidate graph; `feature_moved` reports a display-order change and dirties
nothing, because regeneration order depends only on dependencies. Assembly
component and pattern changes appear as `assembly_component_*` and
`assembly_pattern_*`, and drawing dimension changes as `drawing_dimension_*`.

### Rebase and semantic merge

`musubicad rebase-patch` and `opencad_ai::rebase_patch` compare each target by
stable ID across the old base, the patch result, and the new base.
Structural conflicts carry a `reason`:

| `reason` | Meaning |
|---|---|
| `add_add` | Both sides created the same ID with different content |
| `remove_modify` | One side removed an object the other side changed |
| `anchor_missing` | A feature `position` anchor no longer exists in the new base |
| `order` | Both sides reordered features differently, or the merged order breaks a dependency |
| `invalid_result` | The combined result fails structural validation |

An addition that the new base already contains with identical content is
dropped from the rebased patch, and the rebased patch must still apply to the
new base.

`musubicad merge` and `opencad_ai::semantic_three_way_merge` merge every
collection of the complete design state by stable ID: parameters, features,
sketches, semantic references, assertions, assembly components, instances,
mates, connectors, patterns, and drawing sheets. A side equal to base yields to
the other side's change, addition, or removal; retained objects keep base
order and additions follow in ID order. Feature display order keeps the
reordering side's relative order; features that both sides insert at the same
anchor follow it in order of their first feature ID. The merged result
therefore does not depend on which side is "ours". The combined state must
pass `opencad_ai::validate_design_state`. `musubicad merge` writes back every
merged collection and re-derives `graph/features.json` only when features,
their order, sketches, or semantic references changed.

Rust callers can express an existing design as one structural patch with
`opencad_ai::authoring_patch(&DesignState)`. Applying it to an empty document
of the same kind rebuilds every checked-in example. Source data matches
exactly, and derived sketch profiles and solve state are recomputed.

The preconditions `sketch_exists` (`id`), `sketch_entity_exists`
(`sketch_id`, `entity_id`), and `assertion_exists` (`id`) guard patches that
depend on those objects. They need the complete design state, so they are
evaluated by `build_patch_candidate` and the paths built on it.

### Assembly patch operations

Assembly documents accept these additional operation types (alongside part patches):

| type | fields | effect |
|---|---|---|
| `set_instance_placement` | `instance_id`, `translation_m`, `rotation` | Update instance rigid transform |
| `set_mate_distance` | `mate_id`, `distance_m` | Update a distance mate target |
| `add_connector` | `id`, `name`, `instance_id`, `transform` | Add a named connector frame |
| `set_instance_parameter_override` | `instance_id`, `name`, `value` | Set one exposed parameter of a library part instance, e.g. `"12 mm"` (ADR-113) |
| `remove_instance_parameter_override` | `instance_id`, `name` | Return that parameter to the library default |

```json
{
  "operations": [
    {
      "type": "set_instance_placement",
      "instance_id": "instance:right",
      "translation_m": [0.12, 0.0, 0.0],
      "rotation": [[1,0,0],[0,1,0],[0,0,1]]
    },
    {
      "type": "set_mate_distance",
      "mate_id": "mate:spacing",
      "distance_m": 0.15
    }
  ]
}
```

Semantic diffs report `assembly_instance_*`, `assembly_mate_*`, and `assembly_connector_*` changes.
An override change is an `assembly_instance_changed` entry with field
`parameter_overrides.<name>` and `(library default)` for an absent value.
Overrides merge per parameter: two branches that set different parameters of
one instance combine, and the same parameter set to different values is an
`assembly` conflict with id `<instance>/parameter_overrides/<name>`. Verified
apply refuses a patch that makes any assembly instance fail to regenerate, so
a value the library does not admit is never written. See
[libraries.md](libraries.md#library-designpatch-operations).

### Pattern features

Linear and circular patterns support `operation`: `union` (default) or `cut`. Cut patterns require `target_feature`. Union patterns may set `target_feature` to fuse copies onto an existing body.

```json
{
  "id": "feature:hole_row",
  "name": "Hole Row",
  "definition": {
    "type": "linear_pattern",
    "source_feature": "feature:hole_mount",
    "target_feature": "feature:extrude_base",
    "operation": "cut",
    "direction_m": [1.0, 0.0, 0.0],
    "spacing": { "type": "distance", "length": { "m": 0.02 } },
    "spacing_expr": "hole_pitch",
    "count": 3
  }
}
```

```json
{
  "id": "feature:boss_ring",
  "name": "Boss Ring",
  "definition": {
    "type": "circular_pattern",
    "source_feature": "feature:boss",
    "axis_origin_m": [0.04, 0.03, 0.0],
    "axis_direction_m": [0.0, 0.0, 1.0],
    "count": 4,
    "operation": "union"
  }
}
```

```json
{
  "id": "feature:boss_pair",
  "name": "Boss Pair",
  "definition": {
    "type": "mirror_pattern",
    "source_feature": "feature:boss",
    "plane_origin_m": [0.04, 0.03, 0.0],
    "plane_normal_m": [1.0, 0.0, 0.0],
    "operation": "union"
  }
}
```

Mirror patterns may also use `plane_face_ref` to derive the plane from a persisted face ref (see `bracket_pin_mirror()` in `opencad-feature`):

```json
{
  "id": "feature:pin_mirror",
  "name": "Pin Mirror",
  "definition": {
    "type": "mirror_pattern",
    "source_feature": "feature:pin_tool",
    "plane_face_ref": "ref:face:bracket_top",
    "target_feature": "feature:extrude_base",
    "operation": "union"
  }
}
```

Holes accept `face_ref` for semantic targeting; pass `semantic_refs` during regen so the face resolves from discovery data:

```json
{
  "id": "feature:hole_mount",
  "definition": {
    "type": "hole",
    "face_ref": "ref:face:bracket_top",
    "target_feature": "feature:extrude_base",
    "sketch_feature": "feature:sketch_hole",
    "profile_ref": "sketch:hole/profile:outer"
  }
}
```

Fillet and chamfer `face_ref` select the perimeter edges of the referenced
face, on any face (ADR-018). Before kernel IDs became deterministic
enumeration indices, only top faces worked.

Fillet, chamfer, and shell face references resolve on the body being
modified. On that body, a role that exactly one face carries identifies the
face. A reference that does not resolve fails regeneration instead of
falling back to the top perimeter.

`spacing_expr` is evaluated during regeneration (same timing as `length_expr` on extrude). Use `set_feature_expr` with `field: "spacing_expr"` to patch it parametrically.

## Linked plugin discovery and invocation

`opencad.plugin_list` accepts `{}` and returns manifests in stable lexical ID
order. `opencad.plugin_invoke` accepts `plugin_id`, document `path`, a typed
`request`, optional `dry_run`, optional exporter `output`, and optional opaque
backend `history`. Feature/importer results use the same validated
DesignPatch/history boundary as `opencad.patch_apply_document`; exporter output
is persisted by the host, not by plugin code.

Use [`plugin_list_request.json`](../../examples/agent/plugin_list_request.json)
and [`plugin_invoke_request.json`](../../examples/agent/plugin_invoke_request.json)
as transport examples. The invoke example is a dry run and assumes the caller
has copied `examples/bracket.ocad.d` to `work/bracket.ocad.d`.

## Errors

Standard JSON-RPC error codes:

| Code | Meaning |
|---|---|
| `-32700` | Parse error |
| `-32600` | Invalid request |
| `-32601` | Method not found |
| `-32602` | Invalid params |
| `-32000` | Application error (validation, regen, I/O) |

## Example

See `examples/agent/inspect_request.json`, `examples/agent/query_request.json`,
`examples/agent/plugin_list_request.json`,
`examples/agent/plugin_invoke_request.json`, and the other checked-in requests.

## Assembly bill of materials: `opencad.bom_document`

Parameters: `{ "path": "assembly.ocad.d", "output": "assembly.bom.json" }`;
`output` is optional and supports `.json`/`.csv` outside every source document.
Returns `assembly_doc`, `declared_component_count`, `top_level_instance_count`,
`leaf_part_count`, `leaf_instance_count` and canonical `rows`. Each row contains
verified `source_doc`, `name`, `source_path`, dimensionless `quantity` and
structured root-to-leaf `instance_paths`. Patterns/nested occurrences count;
unused declarations do not. Different resolved files remain separate rows.
Library parts add a `library` object (nickname, entry, revision, description,
sorted `parameter_overrides`) and form one row per entry, revision and
override set; see `docs/api/libraries.md`.
Every assembly snapshot must regenerate completely; missing, mismatched, cyclic
or failed children return an application error before output. Optional tables
use atomic replacement; input graphs remain unchanged. See ADR-047 and the MCP
BOM authoring guide for bounds, example and intentional limitations.

## New documents

`opencad.new_document { path, kind, name, document_id? }` (MCAD-P15-018) writes
an empty `part`, `assembly` or `drawing` and returns `{ created, document_id,
name }`. A path ending in `.ocad` is a packed file; any other path is an
expanded directory. Missing parent folders are created. An existing path is
refused. Without `document_id`, the ID is derived from `name` (see
[New part](desktop.md#new-part)).

## Part libraries: `opencad.lib_*`

`opencad.lib_list`, `opencad.lib_show`, `opencad.lib_search`,
`opencad.lib_verify` and `opencad.lib_pin` match `musubicad lib` (ADR-113).
Every method requires `project_root`, the directory that holds
`musubicad-lib-table.json`. `lib_show` takes `reference` (`nickname:entry`),
`lib_search` takes `query`, `lib_verify` takes an optional `nickname`, and
`lib_pin` takes `nickname`. An argument the method does not take is invalid
params (`-32602`). Only `lib_pin` writes, and it writes only the project
table. See [libraries.md](libraries.md#musubicad-lib-list-show-search-verify-pin).

`opencad.inspect_libraries { path }` (ADR-114, MCAD-P19-002) returns the
read-only part library panel state of one assembly: its design-state
`revision`, the `project_root` (the assembly's own root), the `libraries`
of `lib_list`, every insertable `entries[]` item (`reference`, `pin_ok`,
manifest `entry`), and the library `components[]` the assembly already uses
with their `instances[]` and `parameter_overrides`. A project without a
library table gives empty lists and an `unavailable` reason; a part or
drawing document is refused. Nothing is written.

`opencad.plan_library_insert { path, insert }` and
`opencad.apply_library_insert { path, insert, history? }` (ADR-114 §3,
MCAD-P19-003) insert a library entry into an assembly. `insert` is
`{ revision, reference, name, translation: [x, y, z], rotation?: [x, y, z],
parameter_overrides? }` with explicit-unit literals (`"25 mm"`,
`"180 deg"`); unknown fields are invalid params. The plan returns the
DesignPatch, the reused or new component, the new instance ID, the stored
placement, the instance's regenerated volume and bounds, and the BOM line it
joins. Apply re-plans and commits through DesignPatch history; it returns the
plan, the new revision and the history state. See
[libraries.md](libraries.md#inserting-library-parts-plan_library_insert--apply_library_insert).

`opencad.plan_library_override { path, edit }` and
`opencad.apply_library_override { path, edit, history? }` (ADR-114 §4,
MCAD-P19-004) edit one exposed-parameter override of a library instance.
`edit` is `{ revision, instance, name, value }`; a literal `value` sets or
replaces the override and `null` (or no `value`) removes it. The plan returns
the DesignPatch, `no_op`, the instance's overrides, volume and bounds
`before` and `after`, and the BOM lines it leaves (`bom_line_before`) and
joins (`bom_line_after`). An unchanged value is a no-op: apply then writes
nothing and returns the history unchanged. See
[libraries.md](libraries.md#editing-overrides-plan_library_override--apply_library_override).

## DXF input: `opencad.inspect_dxf` / `opencad.import_dxf`

Inspect parameters: `{ "dxf_path":"source.dxf" }`; returns declared version/unit
and entity counts grouped by layer. Import parameters: `path`, `dxf_path`, new
`sketch_id`, `feature_id`, explicit `layers`; optional `source_unit` (m/mm/cm/in),
`name`, `dry_run` and opaque `history`. Missing units must be supplied; conflicts
refuse. Import returns counts, selected layers/unit, source digest, verification
and `DocumentHistoryState`. Verified DesignPatch/history owns all model changes;
dry-run does not write. Ordinary XY sketch entities store SI coordinates, with
analytic circles/arcs. See ADR-048 and the authoring guide for bounded primitive
support, grid/tolerances, explicit layer selection and unsupported-input refusal.

## STL solid import (MCAD-P12-010)

`opencad.import_stl` takes the same request as MCP `import_stl`: required `path`,
`stl_path`, `feature_id`, `source_unit`; optional `name`, proper `transform`,
`dry_run` and `history`. The result includes source SHA-256, retained attachment,
triangle count, verification and history state. Missing units are invalid params.
CLI: `musubicad import-stl part.ocad.d plate.stl --id feature:plate --unit mm`.
See the MCP authoring guide for bounds, topology, units and refusal semantics.

## Construction geometry patch (MCAD-P13-001)

`set_sketch_construction` takes `sketch_id`, stored `entity_id`, and mandatory
boolean `construction`. Use the existing CLI patch command, Agent document patch
API or MCP verified patch tools. It preserves IDs/constraints and emits
`sketch_entity_modified` with sketch/downstream change impact. Missing entities,
lost consumed profiles and implicit alias rebinding refuse changes. Old entity
flags still default false; no document format version change is required.

## Curve edit planning (MCAD-P13-002)

`opencad.plan_curve_edit` / MCP `plan_curve_edit` take `path` and nested `edit`.
CLI: `musubicad plan-curve-edit part.ocad.d edit.json`. The plan includes sorted
eligible intersections, selected index and a revision-guarded DesignPatch with
`replace_sketch_entity` and `sketch_point_position` expected effect. It is read-only;
existing verified patch/history APIs apply it. Solved-point effects force their
geometry check even when verification is disabled for staged authoring. See the
MCP guide and ADR-051 for supported primitives, units, bounds and failure rules.

`opencad.plan_offset` accepts `{path, edit}` and returns `{patch, curves,
association}` without writing. Edit fields and bounded convex/tangent admission
are specified in the MCP authoring guide (ADR-052). `association` must be
`independent_copy`; apply the returned revision-guarded patch via existing
verified patch/history APIs. It creates an authored sketch, not a persistent
source-dependent offset feature.

Analytic `ellipse` entities are authored/edited with existing typed DesignPatch
operations. Required centre, semiaxes and axis angle use SI literals or named
parameter expressions; the MCP guide documents strict units and the initial
normal-extrusion/centre-constraint scope (ADR-053). Queries identify them as
`ellipse`; verified application/history remains the only write path.

`opencad.inspect_projected_sketch` accepts `{path, feature_id}` and returns
`{feature_id, derived: true, sketch, bindings}` from current graph sources
without writes. `projected_sketch` definitions are authored through existing
DesignPatch feature operations and generate associated sketch outputs; the
MCP guide and ADR-054 define semantic IDs, explicit planes and refusal scope.

## Explicit exploded assembly views (MCAD-P13-006 / ADR-055)

Persist a named presentation with `add_exploded_view`; update it with
`set_exploded_view` (retaining its ID) or delete it with `remove_exploded_view`.
Use the normal dry-run/apply/history commands. Example operation:

```json
{"type":"add_exploded_view","view":{"id":"view:exploded","name":"Exploded",
 "offsets":[{"instance_id":"instance:upper_arm","translation_m":[0.1,0,0]}]}}
```

Offsets are **world-space SI metres**, applied after mechanical regeneration.
Target declared top-level instance IDs exactly; each child assembly moves as one
rigid compound. Unlisted instances stay in place. A view needs a nonempty name
and 1..256 unique offsets; missing/ambiguous targets, nested paths, generated
pattern IDs, non-finite coordinates and values above one million metres refuse.
Remove dependent views or replace their offsets before removing an instance.

Select the saved view with MCP `preview_document` or Agent
`opencad.preview_document` parameters `{"path":"...","exploded_view":"view:exploded"}`.
The result labels the selected presentation and includes a deterministic PNG.
CLI export uses `musubicad preview <assembly> <out.png> --exploded-view view:exploded`.
Omit the selector for the mechanical view. Plain STEP/STL/GLB, drawings, BOM,
interference and URDF retain mechanical positions. Exploded drawing projections,
rotations, internal child offsets and automatic spacing are deferred.
The desktop backend exposes `load_assembly_presentation` for the same contract;
its reports remain mechanical while its render scene uses cloned meshes.

See `examples/agent/add_arm_exploded_view_patch.json` and the saved view in
`examples/robot_arm_assembly.ocad.d`. Do not apply that add operation twice to
an already configured example; edit it with `set_exploded_view` instead.
Presentation tessellations use existing f32 SI coordinates; tests compare bounds
within 1 µm and volume within 1e-10 m³. Analytic Mock/OCCT evidence uses a closed
80×60×6 mm triangle box (2.88e-5 m³), avoiding legacy synthetic Mock extrusions.

## Coupled gear/rack joints (MCAD-P13-007 / ADR-056)

Author `add_joint_coupling`, `set_joint_coupling` or `remove_joint_coupling`
through DesignPatch, dry-run and verified apply/history. Bind **declared joint
IDs**, not guessed instance names. Example operation:

```json
{"type":"add_joint_coupling","coupling":{"type":"gear","id":"coupling:gear",
 "driver_joint":"joint:shoulder","follower_joint":"joint:elbow","ratio":-0.5}}
```

Gear displacement is `follower_rad = ratio * driver_rad`; signed ratio is
explicitly dimensionless. Rack displacement is
`follower_m = metres_per_radian * driver_rad`, with signed SI m/rad coefficient.
Both refer to authored zero; there is no inferred phase or tooth contact.
Drivers must rotate; gear followers rotate, rack followers translate. One owner
per follower, known active source joints, acyclic dependencies and at most 256
relations are required. The entire declared finite driver range must map within
the follower range, and finite ranges must contain zero. Unlimited drivers cannot
feed finite followers. Continuous/continuous gear pairs use unwrapped radians.
Absolute ratios must exceed 1e-12, rack coefficients 1e-9 m/rad; both are at most
1e6 in their respective units. Non-finite values, wrong types, dangling references,
cycles, duplicate owners and explicit follower conflicts refuse atomically.

MCP `inspect_joint_pose`, Agent `opencad.inspect_joint_pose`, or
`musubicad inspect-joint-pose <assembly> joint:shoulder=90deg` inspect the same
read-only backend. Request `positions` is a map from exact `joint:` IDs to strings
with `deg`, `rad`, `mm` or `m`. Response positions use explicit `position_rad` or
`position_m`, `derived`, joint/instance IDs and SI world placements. Bare numbers,
mismatched units, unknown/non-moving joints and out-of-range input refuse.
A -0.5 gear ratio at shoulder 90deg yields derived elbow -45deg; editing the ratio
to -0.25 yields -22.5deg. Do not move source placements to fake the result.

Followers are excluded from independent animation/reach/workspace controls;
shared pose evaluation derives them. Motion interference reuses the existing
sample grid for independent drivers and checks all posed body pairs for coupled
assemblies, including collisions within two moving subtrees. It is sampled
motion evidence, not continuous/all-combinations clearance. The legacy assembly
DOF field remains a mate-solver estimate; derived-coordinate flags identify which
joint coordinates are independently controlled.

Gear URDF emits named zero-offset mimic relationships. Rack URDF and coupled
HTML viewer export refuse before producing artifacts; cross-unit URDF semantics
and JS coupling controls are deferred. Native OCCT executes exact coupled solid
intersections. Mock imported-solid placements have true dimensions/volume, but
exact imported-solid Boolean intersection still refuses. ADR-060 adds bounded
actual mesh member compounds for P13-011.
No fake Mock collision result is accepted. Example: `coupled_arm.ocad.d` with
`examples/agent/add_arm_gear_coupling_patch.json`. The example already contains
that association; use set instead of adding its ID again.

Wire compatibility: coupled followers serialize as `type:"coupled"` with their
owning `coupling_id` and nested physical `motion`. Historical motion enums reject
that tag instead of silently losing the relationship. Current decoding validates
one-to-one guards and returns normal physical joints plus source couplings.
Absent collections remain empty; legacy joint bytes retain their meaning. Do not
strip the wire guard or add a relationship by editing JSON directly.

## Feature editor gateway

`opencad.list_features`, `opencad.plan_feature_edit`, and `opencad.apply_feature_edit` delegate to the same verified backend as Tauri. Read the [typed feature edit contract](feature-editor.md); revision and explicit units are mandatory for mutations.

## Semantic selection gateway

`opencad.inspect_selection_frame`, `opencad.plan_selection_edit` and `opencad.apply_selection_edit` expose the [selection editing contract](selection-editing.md). Pixel picks also return bindings; submit stable target IDs and current source/scene revisions, never inferred feature names or renderer indices.

Interactive sketch forms (P14-004): `inspect_sketches`, `plan_sketch_edit`,
`apply_sketch_edit` share Tauri/Agent/MCP backend solve, DesignPatch verification
and atomic history publication. Use explicit units, stable authored IDs and the
current revision; review never writes. Existing global-workplane sketches only;
unsupported/ambiguous/stale/failed-solve candidates refuse. See
[sketch editing](sketch-editing.md) and `examples/agent/interactive_sketch_edit.json`.
