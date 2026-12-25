# Reviewed offset planes

MCAD-P17-026 / [ADR-124](../adr/ADR-124-reviewed-native-offset-planes.md) offers
one workflow to the desktop app, Agent API and MCP.

1. `inspect_plane_creation(path)` returns document identity and revision, a free
   feature ID, the global `planes` and the usable `datum_planes`, each with its
   `frame`: origin in metres and unit axes.
2. `plan_plane_create(path, create)` returns the DesignPatch, the evaluated
   offset, the new plane's frame and verified evidence. It never writes.
3. `apply_plane_create(path, create, history?)` verifies again, writes atomically
   and returns the feature tree, history and evidence. Pass
   `result.history.history` to the next edit.

Agent names add `opencad.`. Tauri commands are `inspect_plane_creation_cmd`,
`plan_plane_create_cmd` and `apply_plane_create_cmd`. Rust entry points are in
`opencad_desktop::plane_creation`, with `_with_kernel` variants.

```json
{
  "document_id": "doc:native_loft_sections",
  "revision": "READ_CURRENT_FROM_INSPECT_PLANE_CREATION",
  "datum_plane": "feature:top_plane",
  "offset_expr": "mid_height",
  "name": "Upper plane"
}
```

- Give exactly one base: `plane` (`XY`, `XZ` or `YZ`) or `datum_plane` (a listed
  feature ID).
- `offset_expr` is a signed distance along the base normal, with explicit units
  or length parameters. XY faces +Z, YZ faces +X and XZ faces -Y.

Unknown fields, stale revisions, a zero offset, plain numbers and angles are
refused. Creation needs native OCCT.

A new sketch uses the plane through `datum_plane` in its own
[creation request](sketch-creation.md). See the
[runnable example](../../examples/native_offset_plane.md). Regressions:
`cargo test -p opencad-desktop --test plane_creation` and
`python tools/test_native_plane_mcp.py --musubicad target/debug/musubicad`. The
`create_native_plane` eval checks the source.
