# Reviewed sweep creation

MCAD-P17-015 / [ADR-125](../adr/ADR-125-reviewed-native-sweep-controls.md) offers
one workflow to the desktop app, Agent API and MCP.

1. `inspect_sweep_creation(path)` returns document identity and revision, a free
   feature ID, the `modes` offered now, the current body for join and cut, and
   `choices`: every outline and path that fit together, with the path's length
   and ends in metres.
2. `plan_sweep_create(path, create)` returns the DesignPatch, the chosen pair,
   the sweep's own volume, the volume it adds or removes, the final volume and
   verified evidence. It never writes.
3. `apply_sweep_create(path, create, history?)` verifies again, writes atomically
   and returns the feature tree, history and evidence. Pass
   `result.history.history` to the next edit.

Agent names add `opencad.`. Tauri commands are `inspect_sweep_creation_cmd`,
`plan_sweep_create_cmd` and `apply_sweep_create_cmd`. Rust entry points are in
`opencad_desktop::sweep_creation`, with `_with_kernel` variants.

```json
{
  "document_id": "doc:native_sweep_sketches",
  "revision": "READ_CURRENT_FROM_INSPECT_SWEEP_CREATION",
  "sketch_feature": "feature:pipe",
  "profile_ref": "sketch:pipe/profile:outer",
  "path_sketch_feature": "feature:path",
  "mode": "new_body",
  "name": "Reviewed pipe"
}
```

- Copy `sketch_feature`, `profile_ref` and `path_sketch_feature` from one choice.
- `mode`: `new_body` in a part without a body, otherwise `join` or `cut`.

The path is one open chain of lines and arcs that share end points, in its own
sketch on a global, custom or datum plane. It starts on the outline's plane at a
right angle. Unknown fields are rejected.

Refused: sharp corners (a [tangent constraint](sketch-editing.md) between the line and
the arc removes one), bends too tight for the outline, sweeps that would run
into themselves, and joins or cuts that do not change the body or do not leave
one solid. The first three are also refused in a sweep written as a patch
([ADR-126](../adr/ADR-126-refuse-unsound-sweeps.md)).

Creation needs native OCCT. See the
[runnable example](../../examples/native_sweep_sketches.md). Regressions:
`cargo test -p opencad-desktop --test sweep_creation` and
`python tools/test_native_sweep_mcp.py --musubicad target/debug/musubicad`. The
`create_native_sweep` eval checks the preserved source and cuts a fresh native
export across both straight runs.
