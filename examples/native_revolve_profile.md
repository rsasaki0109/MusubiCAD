# Native revolve profile

`native_revolve_profile.ocad.d` holds a 10 × 20 mm rectangle on the global XY
plane (x = 15..25 mm, y = -7..13 mm) and a datum axis along +Y at
x = `axis_u` = 5 mm. It has no body yet.

In the desktop app, open a copy and go to **Revolve**. Choose the rectangle, an
axis and an angle, press **Review revolve**, then **Create reviewed revolve**.
Undo restores the profile.

`agent/create_native_revolve.json` is the matching typed request. Read the
current revision with `inspect_revolve_creation` first.

| Axis | Angle | Radii (mm) | Volume (mm³) |
|---|---|---|---|
| Datum axis | `turn_angle` (90 deg) | 10 / 20 | 1500π = 4712.389 |
| Datum axis | 360 deg | 10 / 20 | 6000π = 18849.556 |
| Global ±Y | 360 deg | 15 / 25 | 8000π = 25132.741 |

To change a made revolve, edit `revolve_angle` in its row of the feature tree. About the
datum axis, `120 deg` gives 2000π = 6283.185 mm³.

```sh
python tools/test_native_revolve_mcp.py --musubicad target/debug/musubicad
```

See the [API](../docs/api/revolve-creation.md) and ADR-116.
