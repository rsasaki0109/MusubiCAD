# Native standard-hole stock

`native_hole_stock.ocad.d` is an uncut 40 × 30 × 10 mm plate with two existing
outward ISO273 M6-normal circle axes at world (12, 9) mm. Its top sketch retains
the `feature:entry_plane` datum driven by `stock_height`; the bottom sketch
retains its original reversed custom frame. Owned semantic end refs and original
circle/parameter sources stay intact when a hole is created.

Open the source in the desktop. Under **Standard hole**, select the original
stock, top or bottom entry, existing circle axis and matching standard. Enter a
unit-bearing bore depth, choose plain/counterbore/countersink and explicit seat
dimensions, press **Review hole**, then **Create reviewed hole**. Review does
not write. Undo restores the uncut stock; a modified stock is no longer offered
for another independently positioned hole in this bounded workflow.

`agent/create_native_hole.json` contains the typed top counterbore intent. Read
its current revision with `inspect_hole_creation` before plan/apply. The plate's
`bore_depth`, `seat_diameter`, `seat_depth` and `seat_angle` are 10 mm, 11 mm,
4 mm and 90 deg. For a countersink choose `included_angle: "seat_angle"` instead
of seat depth; its depth is 2.2 mm. Plain bore uses `{"type":"none"}`.

Independent millimetre expectations:

- Initial stock: 12000 mm³, bounds (0,0,0) to (40,30,10) mm.
- Plain 8 mm blind bore: `12000 - pi*3.3²*8` mm³.
- Counterbore: `12000 - pi*(3.3²*10+(5.5²-3.3²)*4)` =
  11414.595624930078 mm³. Top-entry centre is
  (20.410284792773, 15.307713594580, 4.936059512815) mm.
- Countersink: subtract the bore plus the frustum's excess over its overlapping
  bore: `pi*2.2*(5.5²+5.5*3.3-2*3.3²)/3`. Bottom entry reverses the axial first
  moment; it preserves the outer bounds and same volume.

```sh
musubicad regen examples/native_hole_stock.ocad.d
python tools/test_native_hole_mcp.py --musubicad target/debug/musubicad
```

The actual MCP regression authors the stock using
`agent/create_native_hole_stock_patch.json`, then exercises all three hole forms
from both ends plus both 8 mm blind bores (eight cases), exact Agent parity,
read-only review, refusal/history and fresh native regeneration/export with
independent source/unique-entry/contact/volume/COM grading. Plain blind floors
belong to the hole; retained stock end refs stay unique after cold/warm
regeneration and depth changes. It makes zero
model calls. To regenerate a missing source example, pass
`--write-example examples/native_hole_stock.ocad.d`; existing output refuses
overwriting. See [API admission](../docs/api/hole-creation.md) and ADR-111.

## Rounding an edge

The same plate shows reviewed fillets (P17-017). In a copy, go to **Fillet**,
choose the edges and a radius, press **Review fillet**, then **Create reviewed
fillet**. `agent/create_native_fillet.json` is the matching typed request; read
the current revision with `inspect_fillet_creation` first.

| Edges | Radius | Removed (mm³) |
|---|---|---|
| Top edge, +X side (30 mm) | 2 mm | 120(1 - π/4) = 25.752 |
| Top edge, -Y side (40 mm) | `seat_depth / 2` = 2 mm | 160(1 - π/4) = 34.336 |
| Vertical edge, one corner (10 mm) | 5 mm | 250(1 - π/4) = 53.650 |
| All edges of the top face | 3 mm | 1260(1 - π/4) - 108(5/3 - π/2) = 260.044 |

```sh
python tools/test_native_edge_mcp.py --musubicad target/debug/musubicad
```

See the [API](../docs/api/fillet-creation.md) and ADR-117.

## Cutting an edge

**Chamfer** works the same way with a distance on each face (P17-018). The typed
request is `agent/create_native_chamfer.json`; read the current revision with
`inspect_chamfer_creation` first.

| Edges | Distance | Removed (mm³) |
|---|---|---|
| Top edge, +X side (30 mm) | 2 mm | 30 × 2²/2 = 60 |
| Top edge, -Y side (40 mm) | `seat_depth / 2` = 2 mm | 40 × 2²/2 = 80 |
| Vertical edge, one corner (10 mm) | 5 mm | 10 × 5²/2 = 125 |
| All edges of the top face | 3 mm | 140 × 3²/2 - 4 × 3³/3 = 594 |

The MCP check above covers both features. See the
[API](../docs/api/chamfer-creation.md) and ADR-118.

## Drilling a made hole through

Create the plain hole with a depth of `6 mm`. In its row of the feature tree, open
**Depth and extent**, tick **Through all** and press **Review direction**. The
remaining volume goes from 11794.728 to 11657.881 mm³, and the hole then
follows the thickness of the plate. Clear the box to give a depth again. See the
[API](../docs/api/feature-editor.md) and ADR-148.

## Changing a made seat

A counterbored hole has the fields `bore_depth`, `seat_diameter` and `seat_depth` in
its row of the feature tree. With `seat_diameter` at `13 mm` instead of 11 mm, the
remaining volume goes from 11414.596 to 11263.799 mm³. A countersink has
`seat_included_angle` instead of `seat_depth`.

## Hollowing the plate

**Shell** turns a plain box into a tray or tube (P17-016). In a copy, tick the
faces to leave open, enter the wall thickness, press **Review shell**, then
**Create reviewed shell**. The typed request is `agent/create_native_shell.json`;
read the current revision with `inspect_shell_creation` first.

| Open faces | Walls | Remaining (mm³) |
|---|---|---|
| Top | 2 mm | 12000 - 36 × 26 × 8 = 4512 |
| +X side and top | `seat_depth / 2` = 2 mm | 12000 - 38 × 26 × 8 = 4096 |

```sh
python tools/test_native_shell_mcp.py --musubicad target/debug/musubicad
```

Round the vertical corners before the shell to get rounded walls. See the
[API](../docs/api/shell-creation.md) and ADR-120.
