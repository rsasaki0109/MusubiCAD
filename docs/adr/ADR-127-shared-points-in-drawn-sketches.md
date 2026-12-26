# ADR-127: Drawn lines and arcs share existing points

Status: Accepted for MCAD-P17-028.
Date: 2026-12-26.

## Context

Curves form a loop or a path only when they name the same end points. The canvas
gave every drawn line and arc new points, so several pieces never joined: a bent
sweep path or a triangle needed point IDs typed into a form. Clicks also landed
wherever the pixel was, so a line was never exactly upright and an arc never
continued it smoothly, which sweeps require (ADR-126).

Loop detection had a fault of its own. It compared the stored start of the first
piece with the stored end of the last, so a loop whose last piece was stored the
other way round counted as open. Arcs are always stored counterclockwise, so
drawn loops meet this often.

## Decision

- The `arc` form accepts `start_point` instead of `start_x`/`start_y`, and
  `end_point` instead of `end_direction_x`/`end_direction_y`: an existing ordinary
  point of the sketch. The backend reads its solved position. An end point must
  lie on the circle within 1e-7 m, otherwise the form is refused with the
  distance. Nothing is moved to fit.
- Lines already accept existing point IDs. A line with the same point at both
  ends is now refused.
- In the line and arc tools, a click within 1/75 of the view span of a point from
  the backend's `constraint_targets` uses that point. It is ringed while the
  pointer is near it, and the status line names it.
- Other clicks round to a grid, 1 mm by default; 0 turns it off. It is a view
  setting and is not stored.
- Loop detection walks the pieces and accepts either stored direction.

Existing requests keep their meaning, and the file schema does not change.

## Consequences

- A bent pipe or a closed outline can be drawn with the pointer alone.
- Drawing over an existing point joins it. To place a separate point there, use
  the point form.
- Smooth joins depend on where the arc's centre is placed. There is no tangent
  tool; the join is exact on the grid but is not stored as a constraint. ADR-132 adds the constraint.
- Some existing sketches gain a closed profile. Where a sketch has several loops,
  the first closed one is its `profile:outer`, so that name can move to a loop
  that used to be missed.
- Points named in a batch must exist before the batch.
