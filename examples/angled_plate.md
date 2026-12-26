# A slanted plate with an angle parameter

1. In a new part, add the parameter `lean_angle` = `60 deg`.
2. Create a sketch on XY and draw a rough four-sided outline with **Line**. Start each
   line at the end of the one before.
3. Make the lower line horizontal, and each pair of opposite sides parallel
   ([as here](square_from_relations.md)).
4. Set the lower line to `40 mm` and one side to `30 mm` with **Point distance**.
5. Click the lower line and shift-click that side. Choose **Angle between lines**,
   enter `lean_angle`, review and apply. The sketch is fully constrained.
6. Change `lean_angle`. The area is 40 × 30 × sin(`lean_angle`) mm²: 1039.23 mm² at 60
   degrees and 1200 mm² at 90 degrees.

Step 5 for `plan_sketch_edit` and `apply_sketch_edit`:

```json
{ "operation": "angle", "id": "con:lean", "a": "ent:line_1", "b": "ent:line_4", "expr": "lean_angle" }
```
