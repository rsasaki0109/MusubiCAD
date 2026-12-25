# Reviewed loft creation

MCAD-P17-014 / [ADR-123](../adr/ADR-123-reviewed-native-loft-controls.md) offers
one workflow to the desktop app, Agent API and MCP.

1. `inspect_loft_creation(path)` returns document identity and revision, a free
   feature ID, `max_sections`, the `modes` offered now, the current body for join
   and cut, and `sections`: usable outlines with type, centre, `group` and
   `height_m` (SI units). Outlines of one group can be lofted together.
2. `plan_loft_create(path, create)` returns the DesignPatch, the chosen sections,
   the loft's own volume, the volume it adds or removes, the final volume and
   verified evidence. It never writes.
3. `apply_loft_create(path, create, history?)` verifies again, writes atomically
   and returns the feature tree, history and evidence. Pass
   `result.history.history` to the next edit.

Agent names add `opencad.`. Tauri commands are `inspect_loft_creation_cmd`,
`plan_loft_create_cmd` and `apply_loft_create_cmd`. Rust entry points are in
`opencad_desktop::loft_creation`, with `_with_kernel` variants.

```json
{
  "document_id": "doc:native_loft_sections",
  "revision": "READ_CURRENT_FROM_INSPECT_LOFT_CREATION",
  "sections": [
    {"sketch_feature": "feature:block_low", "profile_ref": "sketch:block_low/profile:outer"},
    {"sketch_feature": "feature:block_mid", "profile_ref": "sketch:block_mid/profile:outer"},
    {"sketch_feature": "feature:block_top", "profile_ref": "sketch:block_top/profile:outer"}
  ],
  "mode": "new_body",
  "name": "Reviewed block"
}
```

- `sections`: two to five outlines of one group, in order from one end to the
  other; either end may come first.
- `mode`: `new_body` in a part without a body, otherwise `join` or `cut`.

Outlines are full circles, or convex polygons with straight, parallel sides, on
parallel global, custom or datum planes. Two sections give straight walls; more
give one smooth surface that passes through every outline and may bulge between
them. Unknown fields are rejected.

Refused: outlines out of order or on the same plane, mixed outlines, surfaces
that would fold or pinch, and joins or cuts that do not change the body or do not
leave one solid.

Creation needs native OCCT. See the
[runnable example](../../examples/native_loft_sections.md). Regressions:
`cargo test -p opencad-desktop --test loft_creation` and
`python tools/test_native_loft_mcp.py --musubicad target/debug/musubicad`. The
`create_native_loft` eval checks the preserved source and slices a fresh native
export at every section.
