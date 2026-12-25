# Native offset plane

This example adds a plane to `native_loft_sections.ocad.d`, whose `Top plane` is
at `top_height` (40 mm).

In the desktop app, open a copy and go to **New plane** in the sketch editor.
Choose **Datum · Top plane**, enter the offset `mid_height`, press **Review new
plane** and then **Create reviewed plane**. The new plane is at 55 mm and follows
both parameters. It appears under **New sketch**, and closed outlines drawn on it
appear under **Loft**.

`agent/create_native_plane.json` is the matching typed request. Read the current
revision with `inspect_plane_creation` first.

| Base | Offset | Origin (mm) |
|---|---|---|
| Top plane | `mid_height` | 0, 0, 55 |
| XY | `25 mm` | 0, 0, 25 |
| XZ | `-15 mm` | 0, 15, 0 |
| YZ | `-top_height` | -40, 0, 0 |

```sh
python tools/test_native_plane_mcp.py --musubicad target/debug/musubicad
```

See the [API](../docs/api/plane-creation.md) and ADR-124.
