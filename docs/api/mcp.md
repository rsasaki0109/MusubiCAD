# MCP server

`musubicad mcp` serves the Model Context Protocol over stdio
([ADR-014](../adr/ADR-014-mcp-server.md)). Every tool delegates to the
[Agent API](agent.md) or to a file-layer function the CLI already uses, so each
change still goes through `DesignPatch` validation, transactions, and history.
No network listener is started.

## Setup

Install the prebuilt CLI (one self-contained executable, checksum-verified;
[ADR-027](../adr/ADR-027-agent-plugin-distribution.md)):

```bash
curl -fsSL https://raw.githubusercontent.com/rsasaki0109/MusubiCAD/main/install.sh | sh
```

On Windows PowerShell:
`irm https://raw.githubusercontent.com/rsasaki0109/MusubiCAD/main/install.ps1 | iex`.

Then add the plugin, which registers this server and the `musubicad` skill,
in Claude Code:

```bash
claude plugin marketplace add rsasaki0109/MusubiCAD
claude plugin install musubicad@musubicad
```

or register only the server:

```bash
claude mcp add musubicad -- musubicad mcp
```

The repository also carries Codex (`.codex-plugin/`), Cursor
(`.cursor-plugin/`), and Gemini CLI (`gemini-extension.json`) manifests and a
`skills.sh.json` listing; they launch the same server but have not been
verified on those hosts yet.

Any host that launches a stdio MCP server with the command `musubicad mcp` works
the same way. Supported protocol versions: `2025-11-25`, `2025-06-18`,
`2025-03-26`, and `2024-11-05`.

## Tools

| Tool | Arguments | Writes | Delegates to |
|---|---|---|---|
| `new_document` | `path`, `kind` (`part`/`assembly`/`drawing`), `name`, optional `document_id` (derived from `name` when omitted) | yes (new path only) | `opencad.new_document` |
| `inspect_document` | `path` | no | `opencad.inspect` |
| `validate_document` | `path` | no | `opencad.validate` |
| `explain_document` | `path` | no | `opencad.explain_document` |
| `bom_document` | `path`, optional `output` (`.json`/`.csv`, outside source models); library rows split by revision and overrides | optional output only | `opencad.bom_document` |
| `query_document` | `path`, `query` | no | `opencad.query_document` |
| `inspect_libraries` | `path` (assembly) | no | `opencad.inspect_libraries` |
| `plan_library_insert` | `path`, `insert` (`revision`, `reference`, `name`, `translation`, optional `rotation`, `parameter_overrides`) | no | `opencad.plan_library_insert` |
| `apply_library_insert` | `path`, `insert`, optional `history` | the assembly, through DesignPatch history | `opencad.apply_library_insert` |
| `plan_library_override` | `path`, `edit` (`revision`, `instance`, `name`, `value` or `null`) | no | `opencad.plan_library_override` |
| `apply_library_override` | `path`, `edit`, optional `history` | the assembly, through DesignPatch history (not for a no-op) | `opencad.apply_library_override` |
| `lib_list` | `project_root` | no | `opencad.lib_list` |
| `lib_show` | `project_root`, `reference` (`nickname:entry`) | no | `opencad.lib_show` |
| `lib_search` | `project_root`, `query` | no | `opencad.lib_search` |
| `lib_verify` | `project_root`, optional `nickname` | no | `opencad.lib_verify` |
| `lib_pin` | `project_root`, `nickname` | `musubicad-lib-table.json` only | `opencad.lib_pin` |
| `authoring_patch` | `path` | no | `opencad_ai::authoring_patch` |
| `patch_dry_run` | `path`, `patch`, `verify` | no | `opencad.patch_dry_run_document` |
| `review_patch` | `path`, `patch`, `output_dir` | review artifacts only | `musubicad review` |
| `patch_apply` | `path`, `patch`, `verify` | yes, only when verified | `opencad.patch_apply_document` |
| `regen_document` | `path` | no | `opencad.regen_document` |
| `inspect_regeneration` | `path` | no | `opencad.inspect_regeneration_document` |
| `inspect_dxf` | `dxf_path` | no | `opencad.inspect_dxf` |
| `import_dxf` | `path`, `dxf_path`, `sketch_id`, `feature_id`, `layers`; optional `source_unit`, `name`, `dry_run`, `history` | verified DesignPatch, except dry-run | `opencad.import_dxf` |
| `import_step` | `path`, `step_path`, `feature_id`, `name`, `operation`, `target_feature`, `translation_mm` | yes | `musubicad import-step` |
| `preview_document` | `path`, `view` (`iso`/`front`/`top`/`right`), `width`, `height`, `style` (`plain`/`studio`/`dark`), `compare_to` (base version of the same part: added material green, removed red, volumes in mm³; [ADR-115](../adr/ADR-115-material-comparison-preview.md)) | no | `opencad.preview_document`; returns MCP `image` content (PNG) plus a text summary |
| `export_document` | `path`, `output` (`.step`/`.stp`, `.stl`, `.3mf`, `.glb`, `.svg`, `.pdf`, `.dxf`, `.urdf`, `.html`) | output files only | `opencad.export` |
| `reach` | `path`, `tool`, `point_m`, `target_m`, `tolerance_m`, `gif`, `frames_per_move`, GIF options | `gif` only | `opencad.reach_document` |
| `animate_joints` | `path`, `output`, `poses` (`"shoulder=60deg,elbow=-45deg"`), `frames_per_move`, GIF options | output GIF only | `opencad.animate_joints_document` |
| `animate_sweep` | `path`, `output`, `param`, `from`, `to` (`"32mm"`), `steps`, GIF options | output GIF only | `opencad.animate_sweep_document` |
| `diff_document` | `before`, `after` or `patch`, `geometry` | no | `opencad.diff_document` |

GIF options are `view`, `style` (`studio` default, `dark`, `plain`), `width`,
`height` or `aspect` (`W:H`), `fps`, and `caption`. The three robot tools build
the same flags the CLI commands parse (`musubicad reach`, `animate-joints`,
`animate-sweep`), so their validation and units are the CLI's; an unknown
parameter name is an error, not ignored.

A successful call returns the delegated JSON result as `structuredContent` and
a pretty-printed text copy in `content`. A failed operation returns
`isError: true`, and its text is the validation message: dependent lists,
unknown references, and conflict reasons are named by stable ID so the agent
can repair its patch. Unknown tools and methods are JSON-RPC errors (`-32602`
and `-32601`).

`patch_dry_run` and `patch_apply` regenerate the model before and after the
patch and check the patch's declared `expected_effects`
([geometry verification](agent.md#geometry-verification)). `patch_apply`
refuses a patch whose model does not regenerate or whose expected effects do
not hold, and the error names the failing feature or effect; the document is
not written. Pass `verify: false` only for a staged authoring step that cannot
regenerate yet.

`new_document` never overwrites an existing path. `review_patch` also writes
the submitted patch as `patch.json` in `output_dir`. On a host without a GPU
adapter it writes the reports without images and sets `images_skipped`. A design without a body
before the patch (for example, a new document) is reviewed against an empty
"before" frame.

## Resources

| URI | Content |
|---|---|
| `musubicad://schema/design-patch` | `schemas/ocad.patch.schema.json` |
| `musubicad://guide/structural-patch` | [Structural patch authoring guide](mcp-authoring-guide.md) |

## Example session

The CLI integration test `modules/cli/tests/mcp.rs` drives a real
`musubicad mcp` process:

1. `new_document` creates an empty part.
2. `patch_dry_run` validates and verifies
   [`examples/agent/author_plate_from_empty_patch.json`](../../examples/agent/author_plate_from_empty_patch.json).
3. `review_patch` renders the before/after review.
4. `patch_apply` writes the part.
5. `regen_document` reports the OCCT volume of a 60 × 40 × 5 mm plate with a
   10 mm through hole.

## Evaluating agent hosts

`tools/mcp_eval.py` measures how well a real MCP host authors parts with
these tools. It runs Claude Code headless, one task at a time, against
`musubicad mcp` with only the `musubicad` tools allowed. It then checks the
result independently:

- `musubicad regen` must report the analytic volume within 0.1 mm³;
- every required named parameter must exist.
- for assembly tasks, the instance and active mate counts must match, and
  `mate_max_error` must be at most 1 µm;
- for drawing tasks, the view projections and dimension lengths (within
  1 µm) must match, and `musubicad export` must render the drawing to SVG.
  Drawing tasks have no expected volume.

The report records pass/fail, volume, turns, cost, and duration for each
task. The tasks are defined in `tools/mcp_eval_tasks.json`:

| Task | What the agent must do | Expected volume |
|---|---|---|
| `enclosure` | Author a 50 × 30 × 15 mm open-top enclosure with 1.5 mm walls from nothing | 5 368.5 mm³ |
| `two_hole_plate` | Author an 80 × 50 × 6 mm plate with two Ø8 mm through holes | 23 396.8 mm³ |
| `slot_plate` | Author a 60 × 40 × 5 mm plate with a 30 × 8 mm through slot (lines and arcs, ADR-021) | 10 548.7 mm³ |
| `edit_bracket` | Widen and thicken the example bracket while keeping it rectangular. Its sketch starts constrained only by side lengths. | 47 371.7 mm³ |
| `sweep_elbow` | Sweep a Ø10 mm section up 30 mm and around a 20 mm radius quarter bend (ADR-023) | 4 823.6 mm³ |
| `coil_spring` | Coil a Ø2 mm wire at a 10 mm radius, 5 mm pitch, 20 mm high (ADR-025); OCCT lands 0.036 mm³ low | 789.6 mm³ |
| `loft_cone` | Loft a Ø40 mm circle into a Ø20 mm circle 30 mm higher (ADR-022) | 21 991.1 mm³ |
| `import_step` | Import a STEP file (exported by a `setup` step) as a fixed solid | 28 328.8 mm³ |
| `fillet_bracket_top` | Round the bracket's top outer edges and hole rim with 1 mm fillets | 28 262.0 mm³ |
| `bracket_drawing` | Draw the bracket (created by a `new` setup step) in front and top views with an 80 mm width dimension | — |
| `assembly_third_bracket` | Add a third bracket instance to the two-bracket assembly and place it with a 120 mm distance mate | 84 986.3 mm³ |

`setup` lists `musubicad` argument lists that run before the agent starts.
Their arguments may use `{root}`, `{workdir}`, and `{document}`. Expected
volumes are analytic, except `fillet_bracket_top`, which uses the verified
fillet golden value. Sketch circles reach the kernel as exact
circles (ADR-020). The first baseline below still built 32-sided polygons.

```bash
python tools/mcp_eval.py --musubicad target/debug/musubicad.exe --out eval.json
python tools/mcp_eval.py --only edit_bracket
python tools/mcp_eval.py --self-test   # checker only, no model calls
```

The harness calls a paid model, so it is not part of CI.

On 2026-09-26, `slot_plate`, `import_step`, and `fillet_bracket_top`
passed 3 of 3 on their first run, for $1.75 in total. `loft_cone` passed on its first run in 8 turns for $0.38; the agent put
the top circle on a raised custom workplane. The agent drew the
slot with lines and endpoint arcs. The first baseline run, on 2026-09-26,
passed 3 of 3 tasks. It cost
$1.54 in total, and each task took 9–16 turns and 26–144 s. In
`edit_bracket`, the agent added horizontal and vertical constraints to the
bracket's under-constrained sketch before editing it.

## Feature editor tools

`list_features`, `plan_feature_edit`, and `apply_feature_edit` provide the [shared part editor contract](feature-editor.md). The local stdio parity test compares the Tauri helpers and MCP source/history at every step; it does not establish an external host run.

## Semantic selection tools

`inspect_selection_frame`, `plan_selection_edit` and `apply_selection_edit` share the Tauri backend [selection contract](selection-editing.md). The native frame query does not rasterize or write. The GPU-free styled `preview_document` image remains a separate API and is not a selection token. Actual MCP stdio source/history parity and local Linux Tauri pointer-selection evidence are included; no external host or paid eval is claimed.

Interactive sketch forms (P14-004): `inspect_sketches`, `plan_sketch_edit`,
`apply_sketch_edit` share Tauri/Agent/MCP backend solve, DesignPatch verification
and atomic history publication. Use explicit units, stable authored IDs and the
current revision; review never writes. Existing global-workplane sketches only;
unsupported/ambiguous/stale/failed-solve candidates refuse. See
[sketch editing](sketch-editing.md) and `examples/agent/interactive_sketch_edit.json`.


## Independent articulated copies

`inspect_articulation_source` takes a source assembly `path` and returns owning
`source_doc`, graph `source_revision`, independent declared joint IDs, an
admission flag/reason, and a parent revision precondition. Use these with
`set_instance_articulation` through normal dry-run/review/apply.
`regen_document` returns a shared sorted `assembly_leaves` scene with structured
instance paths and SI placement/bounds/volume evidence. See
[the articulated-copy contract](articulated-subassemblies.md), its example and
the independently graded `articulated_copy_zero` eval. Hierarchical motion,
reach, URDF and HTML mechanics refuse; this is P13-011, not parent-context
flexibility. Available from current main, after published v0.2.0.


## Parent-context flexible constraints (P13-012)

Current main accepts `context_constraints` in `set_instance_articulation`.
Inspect exact child joint/connector IDs and revision with
`inspect_articulation_source`; the returned `connectors` retain source ownership.
Bind moving `[parent_instance, child_link]` plus owning child DocumentId and
ConnectorId, and target `[fixed_parent_part]` plus the parent DocumentId and
ConnectorId. Author the constraint in a DesignPatch, dry-run, review and apply.
Never modify a child to move one copy. The mandatory `flexible_assembly` guard
refuses older readers, including P13-011 readers.

Outer instances must be fixed; each independent flexible-child coordinate must
be explicitly saved or solved exactly once. Signed-distance constraints drive
bounded prismatic joints; signed-angle constraints drive bounded revolute joints
with explicit `turns` branch selection. Followers remain derived. Unknown,
ambiguous, singular, contradictory, unbound, wrong-unit/range or unsupported
scopes refuse. Static physical consumers share solved leaves;
`regen_document.context_dof` is zero for the admitted bound system. Hierarchical
motion/reach/URDF/HTML still refuse. See ADR-061, the articulated-subassembly API,
`examples/parent_context_slider.ocad.d`, `parent_context_hinge.ocad.d` and their
parent-only patches. Published v0.2.0 predates this API.
