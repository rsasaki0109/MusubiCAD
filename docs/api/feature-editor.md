# Verified feature-tree editor

MCAD-P14-002 implements the first part editor under ADR-058; MCAD-P17-029 adds join and cut
([ADR-128](../adr/ADR-128-reviewed-extrude-join-and-cut.md)). Open a **copy** of
`examples/cubic_plate.ocad.d` in the Tauri desktop. Feature rows show source IDs,
names, suppression and admitted dimension expressions. The creation form selects
an existing authored closed sketch profile and creates a distance extrusion as
a new body, or joined to or cut from the current body. Enter explicit units, for example `10 mm`, or length parameter names.
Review dimension, creation, move or suppression, inspect the exact requested
change and resulting volume, then Apply. Cancel and preview do not write source.
Undo/redo share opaque backend history with parameter edits.

## Shared transports

| Tauri command | Agent method | MCP tool |
|---|---|---|
| `list_document_features_cmd` | `opencad.list_features` | `list_features` |
| `plan_feature_edit_cmd` | `opencad.plan_feature_edit` | `plan_feature_edit` |
| `apply_feature_edit_cmd` | `opencad.apply_feature_edit` | `apply_feature_edit` |

Listing takes `{path}` and returns `{revision, suggested_extrude_id, rows}`. Plan/apply take
`{path, revision, edit}`; apply optionally accepts `history` and returns
`{tree, history, evidence}`. `history.history` is the opaque value for the next
command; clients consume only `can_undo`/`can_redo`. Do not modify snapshots.

`edit` supports these bounded forms, with unknown fields refused:

```json
{"operation":"create_extrude","id":"feature:second","name":"Second prism","sketch_feature":"feature:cubic_sketch","profile_ref":"profile:bezier:ent:cubic","length_expr":"12 mm"}
```

```json
{"operation":"create_extrude","id":"feature:bore","name":"Bore","sketch_feature":"feature:bore_top","profile_ref":"profile:circle:ent:top_circle","length_expr":"30 mm","mode":"cut"}
```

`mode` is `new_body` (default), `join` or `cut`. Join and cut use the part's
current body, which is the last one built. A cut can give `"through_all":true`
in place of `length_expr`; it then passes the whole body and follows its size
([ADR-129](../adr/ADR-129-through-all-cuts-follow-the-body.md)). Their plan also returns `combination`:
`target_feature`, `target_name`, `extrude_volume_m3` for the extrusion alone and
`changed_volume_m3` for the volume added or removed. An extrusion leaves its plane
along the normal. A cut does the same from XY, XZ and YZ, but runs against the
normal from a custom or datum plane. `"reversed":true` runs the other way, in any
mode ([ADR-130](../adr/ADR-130-reversed-extrusions.md)). It is stored as the extent
`reversed` or `reversed_through_all`, which older versions refuse to read.
`"symmetric":true` runs the length to each side of the plane, so the total is twice
`length_expr` ([ADR-131](../adr/ADR-131-symmetric-lengths-stay-symmetric.md)). It
cannot be combined with `reversed`. With `through_all` it cuts through everything on
both sides ([ADR-146](../adr/ADR-146-cut-through-all-to-both-sides.md)), stored as the
extent `through_all_both_sides`, which older versions refuse to read. `"back_length_expr":"4 mm"` also
runs a second length the other way ([ADR-145](../adr/ADR-145-a-length-for-each-side.md)),
and cannot be combined with `reversed`, `symmetric` or `through_all`. It is stored as the extent
`two_sided`, which older versions refuse to read. `set_expression` with the field
`back_length_expr` changes it later.

```json
{"operation":"set_expression","id":"feature:second","field":"length_expr","expr":"10 mm"}
```

```json
{"operation":"set_extent","id":"feature:bore","extent":{"through_all":true,"symmetric":true}}
```

`set_extent` changes where an existing extrusion runs
([ADR-147](../adr/ADR-147-change-where-an-extrusion-runs.md)). `extent` takes the fields
`length_expr`, `through_all`, `reversed`, `symmetric` and `back_length_expr` with the
meaning and limits above, and replaces all of them. `list_features` returns the current
`extent` of each extrusion in the same form. The outline and the result (new body, join
or cut) stay. It also works on holes and standard holes without a seat, which take
`length_expr`, `through_all`, or `symmetric` with `length_expr`
([ADR-148](../adr/ADR-148-change-the-depth-of-a-hole.md)). A join or cut that would no longer change its body is refused.

```json
{"operation":"set_count","id":"feature:pattern_1","count":5}
```

`set_count` changes how many copies a linear or circular pattern has, from 2 to 64
with the original. `list_features` returns the current `count`. A ring spreads its
copies evenly over the full turn again. Every copy must change the body. If the copies
changed equal volumes before, they must still do so, as in
[pattern creation](pattern-creation.md); otherwise a copy meets another one or an edge.

```json
{"operation":"move","id":"feature:second","position":{"before":"feature:cubic_body"}}
```

```json
{"operation":"suppress","id":"feature:cubic_body","suppressed":true}
```

Query the revision before **each** operation. Review the returned concrete
DesignPatch and evidence; apply submits the admitted form intent and revision,
which the backend replans and verifies. Stale revisions refuse. SI evidence has
`volume_m3`, `bounds_size_m`, regenerated feature IDs and `no_op`. No-op preserves
history and skips kernel execution; missing metrics then mean unexecuted, not
an empty result. New candidates regenerate, evaluate required assertions and
prove native tessellation before publication. Source/history remain unchanged
on dependency, units, geometry, assertion or file errors. Files use the existing
atomic writer, with a revision recheck before publication; no cross-process lock
or network collaboration is introduced.

## Scope and limitations

- Creation: existing **authored** closed sketch, normal positive Distance
  extrusion. Stable profile IDs come from backend discovery.
- Join and cut refuse when nothing would change, when the result is not one
  solid, for closed cubic outlines and for sketches on body faces. There is no
  choice of another body. They need
  native OCCT.
- Editing: extrusion length, direction and extent; hole/standard-hole depth;
  counterbore and countersink `bore_depth`, `seat_diameter`, and `seat_depth` or
  `seat_included_angle` (an angle); `revolve_angle` of a revolve; `draft_angle` of a
  planar or cylindrical draft; `thickness_expr` and `length_expr` (height) of a rib;
  `base_thickness`, `rib_height` and `draft_angle` of a tapered rib; `pitch_expr` and
  `height_expr` of a helical sweep; fillet
  radius; chamfer distance; linear pattern spacing and the count of
  linear and circular patterns; shell thickness. Fields with
  stored numbers show an explicit mm or deg expression. Other definitions remain visible
  but do not expose inferred editing forms. No delete/rename/general feature
  definition editor or sketch drawing is included.
- Moves use authored order; dependency admission and the existing deterministic
  regeneration traversal still determine execution. Suppressing any input of an
  active consumer refuses, including sketch/workplane/semantic graph edges.
- Empty part results are admitted if assertions permit; their volume/bounds are
  absent. A body handle may represent a compound: physical solid count is not
  available from the shared kernel interface, so required BodyCount assertions
  on nonempty editor candidates refuse rather than assuming one solid.
- Parameter/history desktop commands now verify part regeneration and display
  mesh before writes. Assembly editing belongs to its separate backend; this
  gateway explicitly accepts parts only. GPU image rasterization happens after
  geometry/mesh verification and remains a separate display operation.
- Mock provides exact cubic analytic volume/bounds but refuses cubic rendering;
  production publication uses OCCT. No `.ocad` schema, migration, dependency or
  kernel feature is added. External Windows/Codex/Cursor/Gemini host checks remain
  separate ecosystem work.

## Evidence

The [extrude steps example](../../examples/native_extrude_steps.md) builds a block
with a boss and a bore; its regressions are
`cargo test -p opencad-desktop --test extrude_combination` and
`python tools/test_native_extrude_mcp.py --musubicad target/debug/musubicad`.

`examples/agent/feature_tree_edit.json` gives a reproducible four-operation
workflow. With a=b=40 mm, the closed cubic area is `3ab/20 = 240 mm²` and the
10 mm prism has volume **2400 mm³**. Profile extrema give XY spans
`4a/9 = 17.777777778 mm`; Z is 10 mm. Tests compare volume at `1e-12 m³` and
conservative native bounding boxes at `3e-7 m` (OCCT includes 0.1 µm shape
tolerance at each bound).

Backend tests exercise both kernels, preview/no-op/stale refusal, dependency
failure, byte-identical file/history/preview preservation after a staged invalid
control edit, and undo/redo. The real MCP stdio test calls the same helpers used
by Tauri and compares source/history after every operation. The MCP eval task
`feature_tree_edit` independently grades source order, suppression, exact profile
identity/expression and analytic volume; no paid host run is implied.

Actual Linux Tauri interactions passed using Xvfb, unmodified WebKit/Tauri and
PRoot mapping of the workspace helper path. The checked-in
`tools/test_tauri_feature_editor.mjs` drives the real WebView controls via its
inspector and verifies review/no-write, create/edit/reorder/suppress, 2400 mm³,
undo/redo canonical source identity and dependency/unit refusal. It is not an
IPC harness. The resulting saved document also passed the independent eval
grader against fresh native regeneration. See the
[interaction test instructions](../developer-guide/desktop-ui.md).
