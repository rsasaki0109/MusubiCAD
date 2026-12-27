# Reviewed chamfer creation

MCAD-P17-018 / [ADR-118](../adr/ADR-118-reviewed-native-chamfer-controls.md)
offers one workflow to the desktop app, Agent API and MCP.

1. `inspect_chamfer_creation(path)` returns document identity and revision, a
   free feature ID, and each selection with its total length, centre and distance
   limit in metres.
2. `plan_chamfer_create(path, create)` returns the DesignPatch, distance, removed
   and remaining volume, and verified evidence. It never writes.
3. `apply_chamfer_create(path, create, history?)` verifies again, writes
   atomically and returns the feature tree, history and evidence. Pass
   `result.history.history` to the next edit.

Agent names add `opencad.`. Tauri commands are `inspect_chamfer_creation_cmd`,
`plan_chamfer_create_cmd` and `apply_chamfer_create_cmd`. Rust entry points are
in `opencad_desktop::chamfer_creation`, with `_with_kernel` variants.

```json
{
  "document_id": "doc:native_hole_stock",
  "revision": "READ_CURRENT_FROM_INSPECT_CHAMFER_CREATION",
  "selection": {"type": "top_edge", "side": "+x"},
  "distance": "2 mm",
  "name": "Reviewed top edge"
}
```

Use a selection from `choices`:

- `{"type": "top_edge", "side": "+x"}` with side `+x`, `-x`, `+y` or `-y`;
- `{"type": "vertical_edge", "corner": "+x+y"}` with corner `+x+y`, `-x+y`,
  `+x-y` or `-x-y` ([ADR-119](../adr/ADR-119-vertical-corner-edge-roles.md));
- `{"type": "face_perimeter", "face": "top"}` with face `top`, `bottom`, `+x`,
  `-x`, `+y` or `-y`.

`distance` is measured on both faces from the original edge. It needs units
(`"2 mm"`, `"0.1 cm"`) or a length parameter, and must be below
`distance_limit_m`. A nearby hole can limit it further. Unknown fields are
rejected.

Not offered: single bottom edges, inner corners, corners split by a slot, edges that touch an earlier
fillet or chamfer, faces with holes, walls that are not at right angles, and
edges of a plate below a higher boss. Also not offered: edges that meet a line splitting a
flat face in two, as in imported meshes and some joined bodies
([ADR-151](../adr/ADR-151-do-not-try-chamfers-beside-split-flat-faces.md)).

Creation needs native OCCT. See the
[runnable example](../../examples/native_hole_stock.md#cutting-an-edge).
Regressions: `cargo test -p opencad-desktop --test chamfer_creation` and
`python tools/test_native_edge_mcp.py --musubicad target/debug/musubicad`.
The `create_native_chamfer` eval checks the preserved source and a fresh native
export.
