# ADR-143: Drawn arcs can follow their lines

Status: Accepted for MCAD-P17-046.
Date: 2026-12-27.

## Context

The arc tool (ADR-104) stores the angles of the drawn arc, so a `tangent` constraint
turns the line and never the arc (ADR-132). An arc drawn between two lines whose
directions are set could not be made smooth at both ends. ADR-142 added arcs without
stored angles, but only `round_corner` created them.

## Decision

The `arc` form accepts `follow_ends`. When true, the arc is stored without angles
(ADR-142). It defaults to false, and existing requests keep their exact result. In the
editor it is the checkbox **Arc turns with its lines** next to the arc controls.

It is not the default. A path drawn on the grid is often already smooth. With free
angles, one later constraint could turn the arc and break the join at its other end.
Stored angles also keep the file readable for older versions.

## Consequences

- With both lines held and a `tangent` at each end, the arc turns by exactly the angle
  between them; checked from 45 to 130 degrees.
- Such an arc has two more degrees of freedom. Its radius can change while the lines
  turn, unless a `radius` constraint holds it. The `radius` sketch form accepts only
  circles so far; DesignPatch adds the constraint to an arc.
- Arcs that already exist keep their angles.
- The file schema does not change beyond ADR-142.
