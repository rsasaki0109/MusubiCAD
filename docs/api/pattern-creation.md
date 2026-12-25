# Reviewed pattern creation

MCAD-P17-019 / [ADR-122](../adr/ADR-122-reviewed-native-pattern-controls.md)
offers one workflow to the desktop app, Agent API and MCP.

1. `inspect_pattern_creation(path)` returns document identity and revision, a
   free feature ID, `max_count` and `choices`. Each choice is a solid to repeat
   and its target body, with the solid's volume and centre and the ring axis
   (SI units).
2. `plan_pattern_create(path, create)` returns the DesignPatch, resolved spacing,
   volume changed by each copy, the centre of every copy's change, the final
   volume and verified evidence. It never writes.
3. `apply_pattern_create(path, create, history?)` verifies again, writes
   atomically and returns the feature tree, history and evidence. Pass
   `result.history.history` to the next edit.

Agent names add `opencad.`. Tauri commands are `inspect_pattern_creation_cmd`,
`plan_pattern_create_cmd` and `apply_pattern_create_cmd`. Rust entry points are
in `opencad_desktop::pattern_creation`, with `_with_kernel` variants.

```json
{
  "document_id": "doc:native_pattern_stock",
  "revision": "READ_CURRENT_FROM_INSPECT_PATTERN_CREATION",
  "source_feature": "feature:pin",
  "target_feature": "feature:plate",
  "mode": "cut",
  "layout": {"type": "linear", "direction": "+x", "spacing": "hole_pitch"},
  "count": 2,
  "name": "Reviewed holes"
}
```

- `mode`: `cut` or `join`.
- `layout`: `linear` with `direction` (`+x`, `-x`, `+y`, `-y`, `+z`, `-z`) and
  `spacing` between neighbours, or `{"type": "circular"}` for even steps around
  the returned vertical axis. Spacing needs units (`"20 mm"`) or a length
  parameter.
- `count`: 2 to 64, including the original.

Unknown fields are rejected. The solid must be a new-body extrusion made after
the target, and no active feature may use either body.

Refused: copies that miss the target, overlap, or cross an edge, hole or step,
because every copy must change the same volume; and results without a closed
display mesh, such as copies that only touch.

Creation needs native OCCT. See the
[runnable example](../../examples/native_pattern_stock.md). Regressions:
`cargo test -p opencad-desktop --test pattern_creation` and
`python tools/test_native_pattern_mcp.py --musubicad target/debug/musubicad`.
The `create_native_pattern` eval checks the preserved source and a fresh native
export.
