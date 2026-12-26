# A trapezoid that stays symmetric

1. In a new part, add the parameter `side` = `40 mm`. Create a sketch on XY and draw a
   rough four-sided outline with **Line**. Start each line at the end of the one before.
2. Draw an axis through the middle, from below to above the outline. Mark it as
   construction geometry and make it a **Vertical line**.
3. Click the two lower corners, holding Shift for the second, then shift-click the axis.
   The form shows **Points symmetric about a line**. Review and apply. Do the same with
   the two upper corners.
4. Set **Point distance**: `side` between the lower corners, `20 mm` between the upper
   ones and `26 mm` along one slanted line.
5. Change `side`. The outline stays symmetric. At 40 mm its height is 24 mm and its area
   720 mm².

Step 3 for `plan_sketch_edit` and `apply_sketch_edit`:

```json
{ "operation": "symmetric", "id": "con:low", "a": "ent:line_1_a", "b": "ent:line_1_b", "line": "ent:line_5" }
```
