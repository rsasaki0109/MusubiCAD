# Native extrude steps

This example turns the outlines in `native_loft_sections.ocad.d` into a block with
a boss and a bore, using only the extrude form.

In the desktop app, open a copy and go to **Feature tree**. For each row, choose
the outline, length and result, press **Review creation** and then **Apply
reviewed edit**. Undo goes back one step.

| Step | Outline | Length | Result | Change (mm³) | Volume (mm³) |
|---|---|---|---|---|---|
| Block | Block bottom, on XY | `mid_height` = 15 mm | New body | | 18000 |
| Boss | Block middle, 15 mm up | `10 mm` | Join | adds 4800 | 22800 |
| Bore | Bore top, 40 mm up | `30 mm` | Cut | removes 2309.071 | 20490.929 |

The bore runs down from its plane, so only its last 15 mm meet the part.

For a bore that always passes the whole part, choose **Bore bottom** and **Cut
through current body**. It needs no length and follows `mid_height`.

**Direction: Reversed** runs from the sketch plane the other way. After the Block
step, **Block top** with `25 mm`, Join and Reversed adds 19500 mm³
between the block and the plane at 40 mm. **Both sides, the same** instead runs 25 mm to each
side of that plane and adds 39000 mm³. **Both sides, different lengths** has a second
field: `5 mm`, and `25 mm` the other way, adds 23400 mm³. With **Cut through current
body**, **Both sides, the same** passes everything above and below the sketch plane.

To change a made extrusion, open **Direction and extent** in its row of the feature
tree, choose the new direction or length and press **Review direction**. With **Both
sides, different lengths** and `4 mm`, the Block step grows from 18000 to 22800 mm³.

`agent/create_native_extrudes.json` holds the same steps as typed requests. Read
the current revision with `list_features` before each one.

```sh
python tools/test_native_extrude_mcp.py --musubicad target/debug/musubicad
```

See the [API](../docs/api/feature-editor.md) and ADR-128.
