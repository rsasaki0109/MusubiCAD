# Make a crooked outline square

1. In a new part, create a sketch on XY. With **Line**, draw a rough four-sided
   outline. Start each line at the end of the one before.
2. With **Select**, click the lower line. Under **Constrain selected geometry**, choose
   **Horizontal line**, review and apply.
3. Click the left side and shift-click the right side. The form shows **Parallel
   lines**. Review and apply.
4. Click the lower line and shift-click a side. Choose **Lines at a right angle**.
5. Relate the lower line and one side, then both sides, with **Lines of equal length**.
6. Set the **Point distance** between the ends of the lower line to `40 mm`. The sketch
   is fully constrained: a 40 mm square, whatever the first lines looked like.

One of these steps for `plan_sketch_edit` and `apply_sketch_edit`:

```json
{ "operation": "perpendicular", "id": "con:control_3", "a": "ent:line_1", "b": "ent:line_2" }
```
