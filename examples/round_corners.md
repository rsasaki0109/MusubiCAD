# Round the corners of an outline

1. In a new part, create a sketch on XY.
2. With **Rectangle**, click (0, 0) and (40, 20). Review and apply.
3. With **Select**, click a corner. **Round a corner** shows it. Enter `5 mm`, review
   and apply. Repeat for the other corners.
4. Extrude the outline by `10 mm`. Its volume is 7785.398 mm³: 8000 mm³ less
   4 × (1 − π/4) × 5² × 10.

The same edit for `plan_sketch_edit` and `apply_sketch_edit`, as the only operation:

```json
{ "operation": "round_corner", "id": "ent:round_1", "corner": "ent:rectangle_1_p1", "radius": "5 mm" }
```

`inspect_sketches` lists the corners in `corner_targets.points`. If the rectangle has
width and height dimensions, they keep working: the original lines stay as
construction geometry ([ADR-133](../docs/adr/ADR-133-round-sketch-corners.md)).

## Corners that turn

A corner between lines that are not both level or upright turns with them. In a
parallelogram whose corner has the angle parameter `lean_angle` (see
[angled_plate.md](angled_plate.md)), round the corners and change `lean_angle`: the arcs
keep their radius and stay smooth.

A corner rounded with an older version keeps its angles. Click its arc, then review and
apply **Let an arc turn** ([ADR-144](../docs/adr/ADR-144-release-stored-arcs.md)):

```json
{ "operation": "release_arc", "id": "ent:round_1" }
```
