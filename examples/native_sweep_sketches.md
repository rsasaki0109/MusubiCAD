# Native sweep sketches

`native_sweep_sketches.ocad.d` holds three outlines on XY and two paths on XZ,
and no body.

| Sketch | Shape |
|---|---|
| Pipe outline | Circle, `pipe_radius` = 5 mm |
| Bore outline | Circle, `bore_radius` = 3 mm |
| Rail outline | 4 × 6 mm rectangle, 6 mm from the path |
| Bent path | 30 mm up, a quarter bend of 20 mm radius, then 25 mm across |
| Sharp path | 30 mm up, then 30 mm across without a bend |

In the desktop app, open a copy and go to **Sweep**. Choose an outline and path,
press **Review sweep**, then **Create reviewed sweep**. Undo restores the sketches.

`agent/create_native_sweep.json` is the matching typed request. Read the current
revision with `inspect_sweep_creation` first.

| Along the bent path (86.416 mm) | Result | Volume (mm³) |
|---|---|---|
| Pipe outline | New body | 6787.091 |
| then Bore outline | Cut 2443.353 | 4343.738 |

The sharp path is refused: the kernel would drop half of the pipe.

```sh
python tools/test_native_sweep_mcp.py --musubicad target/debug/musubicad
```

To draw such a path yourself, use Draw line and Draw arc on a new XZ sketch and
start each piece at the end of the last one.
[`agent/draw_joined_path.json`](agent/draw_joined_path.json) holds the same steps
as typed requests.

See the [API](../docs/api/sweep-creation.md) and ADR-125.
