# ADR-137: Enter the angle seen between two lines

Status: Accepted for MCAD-P17-039.
Date: 2026-12-26.

## Context

An `angle` constraint stores the directed angle from `line_a` to `line_b`,
counterclockwise. In a drawn outline each line starts where the one before ends, so
the directed angle is not the one seen in the corner: a 30 degree corner is stored as
150 or 210 degrees. The solver also accepts the stored angle plus 180 degrees.

## Decision

The sketch form `{"operation": "angle", "id", "a", "b", "expr"}` takes the angle that is
seen between two existing lines, above 0 and below 180 degrees:

- If the lines meet, it is the angle in that corner.
- Otherwise it is the crossing angle that is nearest to `expr` now.

The backend chooses the order of the lines, and stores `expr` or `180 deg - expr`. The
constraint stays a plain directed angle, and the file schema does not change (ADR-138
later adds a type that also refuses the opposite direction). `expr`
is one value, parameter or product, because expressions have no parentheses.

After solving, the directed angle must match within 1e-6 rad. Otherwise a line was
turned around, and the edit is refused.

## Consequences

- The order in which the lines are picked does not matter.
- The list of constraints can show `180 deg - 30 deg` for an entered `30 deg`.
- A change of about 90 degrees or more from the drawn angle can be refused. Set an
  angle in between first. ADR-138 removes this limit.
- The check runs when the constraint is added. A later parameter change of 90 degrees
  or more can still turn a line around. ADR-138 fixes this for new angles.
