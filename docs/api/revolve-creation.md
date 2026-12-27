# Reviewed revolve creation

MCAD-P17-013 / [ADR-116](../adr/ADR-116-reviewed-native-revolve-controls.md)
offers one workflow to the desktop app, Agent API and MCP. Geometry limits come
from [rectangular revolves](rectangular-revolves.md).

1. `inspect_revolve_creation(path)` returns document identity and revision, a
   free feature ID, and each admitted rectangle/axis pair with radii and height
   in metres.
2. `plan_revolve_create(path, create)` returns the DesignPatch, angle, volume,
   world bounds and verified evidence. It never writes.
3. `apply_revolve_create(path, create, history?)` verifies again, writes
   atomically and returns the feature tree, history and evidence. Pass
   `result.history.history` to the next edit.

Agent names add `opencad.`. Tauri commands are `inspect_revolve_creation_cmd`,
`plan_revolve_create_cmd` and `apply_revolve_create_cmd`. Rust entry points are
in `opencad_desktop::revolve_creation`, with `_with_kernel` variants.

```json
{
  "document_id": "doc:native_revolve_profile",
  "revision": "READ_CURRENT_FROM_INSPECT_REVOLVE_CREATION",
  "sketch_feature": "feature:sketch_revolve_profile",
  "profile_ref": "sketch:revolve_profile/profile:outer",
  "axis": {"type": "datum", "feature_id": "feature:revolve_axis"},
  "angle": "turn_angle",
  "name": "Reviewed quarter bushing"
}
```

A global axis is `{"type": "global", "axis": "Y", "reversed": false}`. The turn
is right-handed about the axis direction, so `reversed` picks the other side
for a partial turn. `angle` needs units (`"360 deg"`, `"1.5 rad"`) or an angle
parameter, above 0 and at most 360 deg. The field `revolve_angle` changes it later in
the [feature tree](feature-editor.md). Unknown fields are rejected.

`choices` is empty when:

- the part already has a body;
- no active rectangle lies on a global plane beside, and parallel to, an axis;
- the rectangle touches or crosses the axis.

See the [runnable example](../../examples/native_revolve_profile.md).
Regressions: `cargo test -p opencad-desktop --test revolve_creation` and
`python tools/test_native_revolve_mcp.py --musubicad target/debug/musubicad`.
The `create_native_revolve` eval checks the preserved source and a fresh native
export.
