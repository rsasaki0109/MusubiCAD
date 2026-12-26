# ADR-132: Tangent lines and arcs

Status: Accepted for MCAD-P17-033.
Date: 2026-12-26.

## Context

Sweeps need paths whose lines and arcs continue each other smoothly (ADR-126).
On the canvas that depended on where the arc's centre was clicked (ADR-127). The
stored constraint `tangent` existed, but no control offered it.

It also failed for lines and arcs that share an end, as drawn ones do. Its
equation compares the centre's distance from the line with the radius. When the
line already ends on the arc, that distance cannot exceed the radius and reaches
it only to second order. The equation has no slope at its solution, so the solver
stopped after 50 iterations and the edit was refused.

## Decision

- When an end of the line is an end of the arc, `tangent` makes the line square
  to the radius at that end. The ends count as shared when they are the same
  point or are held together directly by a `coincident` constraint. In all other
  cases the equation is unchanged.
- The sketch editor accepts `{"operation": "tangent", "id", "line", "curve"}`,
  where `curve` is a circle or an arc. `constraint_targets` lists `arcs`.
- On the canvas, click a line and Shift-click a circle or an arc, or choose
  **Line tangent to circle or arc**.

## Consequences

- The angles at which an arc starts and ends are authored values, not unknowns
  (ADR-021). The line therefore turns to meet the arc. The arc can move or change
  its radius but does not turn. If the line is also horizontal or vertical and the
  arc leaves in another direction, the constraint is refused as contradictory.
- Drawn coordinates stay as authored. The solved sketch follows the constraint.
- The line may leave the arc in either direction. The solver keeps the one nearer
  to the drawing, which can be a fold back over the arc; a sweep refuses that.
- An arc without a shared end is treated as its whole circle.
- The file schema does not change. Older versions read these files, but fail to
  solve them when a line and an arc share an end and are not drawn tangent already.
- Two arcs, or an arc and a circle, cannot be made tangent.
