# Smooth a drawn path

A sweep needs a path without corners. Here the last line leaves the arc at an
angle, and a tangent constraint turns it.

1. Open `examples/native_sweep_sketches.ocad.d` from a copy and create a sketch on XZ.
2. With **Line**, click (0, 0) and (0, 30). Review and apply.
3. With **Arc**, clockwise, click the centre (20, 30), the end of the line and
   (20, 50). Review and apply.
4. With **Line**, click the end of the arc and (45, 56). Review and apply. A sweep
   along this path is refused because of its sharp corner.
5. With **Select**, click the last line, then Shift-click the arc. The form shows
   **Line tangent to circle or arc**. Review and apply. The line is now level.

The same edit for `plan_sketch_edit` and `apply_sketch_edit`:

```json
{ "operation": "tangent", "id": "con:control_1", "line": "ent:line_2", "curve": "ent:arc_1" }
```

The line turns and the arc does not. The drawn coordinates stay in the source; the
solved sketch follows the constraint
([ADR-132](../docs/adr/ADR-132-tangent-lines-and-arcs.md)).

To turn the arc instead, check **Arc turns with its lines** before drawing it
(`"follow_ends": true`). Hold the directions of both lines and set the
**Radius** of the arc, then make each line tangent
to the arc ([ADR-143](../docs/adr/ADR-143-drawn-arcs-can-follow-their-lines.md)).
