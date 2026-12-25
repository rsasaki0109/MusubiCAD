# ADR-122: Reviewed native controls for admitted patterns

Status: Accepted for MCAD-P17-019.
Date: 2026-12-25.

## Context

Linear and circular pattern features exist, but could only be authored as a
patch. Their executor repeats a whole body and joins it to, or cuts it from, a
target. It accepts copies that miss the target, overlap or run over an edge, and
then returns a body with fewer or partial copies and no error.

## Decision

Offer pairs of bodies that no active feature uses: a new-body extrusion to
repeat, and an earlier body as the target. The request names the pair, `cut` or
`join`, a layout, a count from 2 to 64 that includes the original, and a name.

- A row takes one of the six axis directions and a spacing with units or a
  length parameter. The expression is kept in the feature.
- A ring makes even steps of a full turn around the vertical axis through the
  middle of the target's bounds. The axis is advertised, rounded to 1 nm, and
  stored as fixed numbers.

The plan applies the copies one at a time. Each must change the target by the
same volume as the original, within 1e-6 of that volume plus 1e-10 of the body,
and the centre of the changed material must be the original's centre moved by
the placement. This refuses copies that miss, overlap, coincide, or cross an
edge, a hole or a step. Copies that only touch are refused when the result has
no closed display mesh.

The real feature is then regenerated and must match the volume and first moment
of that sequence, have a closed display mesh and pass the document's assertions.
Review never writes. Apply verifies again and uses the shared DesignPatch,
history and file publication. No schema or kernel change is needed.

## Consequences

- An existing hole, fillet or joined boss cannot be repeated; extrude the solid
  to repeat as a separate body first.
- Rings follow the target only when they are created. If the target is resized
  later, the axis stays where it was.
- Later parameter changes regenerate through the ordinary feature path, which
  does not repeat the check of each copy.
- Partial turns, other axes, two-direction grids and mirrors are not offered.
