# ADR-142: Arcs that follow their ends

Status: Accepted for MCAD-P17-045.
Date: 2026-12-27.

## Context

An arc stores the angles at which it starts and ends (ADR-021). They may name
parameters (ADR-024), but the solver never changes them. A rounded corner (ADR-133)
therefore kept its opening when its lines turned. After a change of an angle or of the
length of a triangle's side, the arc no longer met the lines smoothly. Since ADR-141
such an outline can be refused.

The new angles cannot be written as an expression in general: they depend on the
solution of the whole sketch.

## Decision

`start_angle` and `end_angle` become optional, together. An arc without them runs
counterclockwise from `start_point` to `end_point`. Both points are then required and
must differ. One angle alone is an error.

The solver holds both points at the distance `radius` from the centre, in metres. The
arc has two more degrees of freedom than one with angles, which two `tangent`
constraints take away. Its angles are computed from the solved points where they are
needed and never stored.

`round_corner` leaves the angles out unless both lines are held by `horizontal` or
`vertical`. Between such lines the arc cannot turn, and the file stays readable for
older versions.

A flag next to the angles was rejected. Published readers would ignore it and build the
old opening without an error. They refuse an arc without angles.

## Consequences

- A rounded corner keeps its exact shape for any angle between its lines that leaves
  room for the radius. A parallelogram was checked from 40 to 140 degrees with one to
  four round corners.
- Corners that were rounded before keep their stored angles. Undo the rounding and
  round again to let them follow.
- Offset and DXF import still store angles. The arc tool does so by default (ADR-143).
- The change is additive: existing files are read, solved and written unchanged, and
  no migration is needed. Files with such an arc need this version.
