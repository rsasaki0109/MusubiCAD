# A hole that slides along a slanted line

1. In a new part, create a sketch on XY and draw an outline with **Line**. Draw a slanted
   line inside it and mark that line as construction geometry.
2. Draw a **Circle** near the slanted line. Select it, choose **Circle diameter**, enter
   `9 mm`, then review and apply.
3. Choose **Point on a line**, click the centre of the circle, then shift-click the
   slanted line. Review and apply. The centre moves onto the line and can still slide
   along it.
4. Set **Point distance** from one end of the slanted line to the centre. Changing it
   moves the hole along the line.

Step 3 for `plan_sketch_edit` and `apply_sketch_edit`:

```json
{ "operation": "point_on_line", "id": "con:slide", "point": "ent:circle_1_center", "line": "ent:line_5" }
```
