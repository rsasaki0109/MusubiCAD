# Reviewed shell creation

MCAD-P17-016 / [ADR-120](../adr/ADR-120-reviewed-native-shell-controls.md)
offers one workflow to the desktop app, Agent API and MCP.

1. `inspect_shell_creation(path)` returns document identity and revision, a free
   feature ID, the body that can be hollowed (size and corner radii in metres)
   and the faces that can be opened. `body` is `null` when nothing is offered.
2. `plan_shell_create(path, create)` returns the DesignPatch, thickness, size of
   the hollow, removed and remaining volume, and verified evidence. It never
   writes.
3. `apply_shell_create(path, create, history?)` verifies again, writes atomically
   and returns the feature tree, history and evidence. Pass
   `result.history.history` to the next edit.

Agent names add `opencad.`. Tauri commands are `inspect_shell_creation_cmd`,
`plan_shell_create_cmd` and `apply_shell_create_cmd`. Rust entry points are in
`opencad_desktop::shell_creation`, with `_with_kernel` variants.

```json
{
  "document_id": "doc:native_hole_stock",
  "revision": "READ_CURRENT_FROM_INSPECT_SHELL_CREATION",
  "open_faces": ["top"],
  "thickness": "2 mm",
  "name": "Reviewed box"
}
```

`open_faces` lists one to five returned faces, each once: `top`, `bottom`, `+x`,
`-x`, `+y`, `-y`. Their order does not matter. `thickness` is measured inward and
needs units (`"2 mm"`, `"0.1 cm"`) or a length parameter. Unknown fields are
rejected.

The current body must be a plain upright box. Its vertical corners may be
rounded; then only `top` and `bottom` can be opened, and the walls must be
thinner than the corner radius. Make holes after the shell.

Refused: walls that leave no hollow, results that differ from uniform walls or
have no closed display mesh, and openings that would change the outer size. Walls
of 0.05 mm and hollows of 0.1 mm work on the example plate
([ADR-121](../adr/ADR-121-millimetre-shell-operation.md)).

Creation needs native OCCT. See the
[runnable example](../../examples/native_hole_stock.md#hollowing-the-plate).
Regressions: `cargo test -p opencad-desktop --test shell_creation` and
`python tools/test_native_shell_mcp.py --musubicad target/debug/musubicad`.
The `create_native_shell` eval checks the preserved source and a fresh native
export.
