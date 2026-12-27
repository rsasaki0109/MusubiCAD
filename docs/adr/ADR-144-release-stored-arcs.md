# ADR-144: Release arcs that store their angles

Status: Accepted for MCAD-P17-050.
Date: 2026-12-27.

## Context

Arcs without stored angles turn with the lines at their ends (ADR-142). The arc tool and
new round corners can create them, but an arc that already stores its angles had to be
drawn or rounded again, which loses its ID and the constraints on it.

## Decision

The sketch form `release_arc` removes both angles from one arc. It is the only operation
in its edit. `inspect_sketches` lists the arcs it accepts in `releasable_arcs`: those
with two different end points whose angles name no parameter. Angles that name a
parameter already turn with it, and removing them would drop what the author wrote.

The shape must not change. The solver starts from the stored coordinates, and without
the angles it could find another solution. The same edit therefore stores each point
and radius of the sketch where it is now, if it differs. Coordinates that name a
parameter are kept. If a point or radius would still move by more than 1e-7 m, the form
is refused and asks for dimensions.

An arc that keeps its angles can be smooth without a `tangent` constraint. The form adds
one, `con:<arc>_smooth_<n>`, for each line that shares an end and is at a right angle to
the radius there within 1e-6, unless the direction is already held.

There is no form for the way back. Undo restores the source exactly.

## Consequences

- Corners rounded before ADR-142 can follow their lines. A parallelogram with four such
  corners was released and checked from 45 to 120 degrees.
- Features that use the outline keep it: IDs and shape stay the same.
- Files with a released arc need this version, like others with ADR-142 arcs. The file
  schema does not change.
- An arc without a radius dimension can change its radius when its lines turn.
