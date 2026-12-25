# Native loft sections

`native_loft_sections.ocad.d` holds outlines on three parallel planes and no body.
`mid_height` and `top_height` place the two upper planes. To add another one, see
the [offset plane example](native_offset_plane.md).

| Plane | Height (mm) | Block outline (mm) | Bore radius (mm) | Centre (mm) |
|---|---|---|---|---|
| Bottom | 0 | 40 × 30 | 8 | 0, 0 |
| Middle | 15 | 24 × 20 | 5 | 2, 1 |
| Top | 40 | 30 × 26 | 7 | 0, 0 |

In the desktop app, open a copy and go to **Loft**. Add outlines in order, press
**Review loft**, then **Create reviewed loft**. Undo restores the outlines.

`agent/create_native_loft.json` is the matching typed request. Read the current
revision with `inspect_loft_creation` first.

| Sections | Result | Volume (mm³) |
|---|---|---|
| Block bottom, middle | New body, straight walls | 12200 |
| Block bottom, middle, top | New body, smooth walls | 24038.461 |
| then Bore bottom, middle, top | Cut 4106.390 | 19932.071 |

Bottom, top, middle is refused, because the outlines are out of order.

```sh
python tools/test_native_loft_mcp.py --musubicad target/debug/musubicad
```

See the [API](../docs/api/loft-creation.md) and ADR-123.
