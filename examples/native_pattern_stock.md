# Native pattern stock

`native_pattern_stock.ocad.d` holds a 60 × 40 × 8 mm plate and one separate pin:
radius 3 mm, 12 mm long, centred at x = 18 mm, y = 14 mm. Both stand on z = 0.

In the desktop app, open a copy and go to **Pattern**. Choose cut or join, a
layout and a count, press **Review pattern**, then **Create reviewed pattern**.
Undo restores the two bodies.

`agent/create_native_pattern.json` is the matching typed request. Read the
current revision with `inspect_pattern_creation` first.

| Copies | Layout | Each copy (mm³) | Result (mm³) |
|---|---|---|---|
| Cut | Row of 2 along +X, `hole_pitch` (20 mm) | 72π = 226.195 | 18747.611 |
| Join | Row of 3 along +Y, 1 cm | 36π = 113.097 | 19539.292 |
| Cut | Ring of 4 | 72π = 226.195 | 18295.221 |

A row of 3 along +X at 20 mm is refused: the third hole would cross the edge.

To change a made pattern, enter the **Number of copies** in its row of the feature
tree and press **Review count**. A cut row of 3 at `7 mm` goes from 18521.416 to
18069.027 mm³ with 5 copies. Eight copies are refused, because the last ones miss the
plate or cross its edge.

```sh
python tools/test_native_pattern_mcp.py --musubicad target/debug/musubicad
```

See the [API](../docs/api/pattern-creation.md) and ADR-122.
