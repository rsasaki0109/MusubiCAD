# ADR-139: Points on a line

Status: Accepted for MCAD-P17-042.
Date: 2026-12-26.

## Context

A sketch could join a point to an end of a line (`coincident`) or to its middle
(`midpoint`), but not let it slide along the line. No stored constraint expressed
this.

## Decision

Add the constraint type `point_on_line` with `point` and `line`. The line counts as
endless, as it does for `tangent` and `symmetric`. The residual is the signed distance
from the point to it in metres, so it removes one degree of freedom. The line must be
longer than the degeneracy tolerance of 1e-12 m, before and after solving.

The sketch form of the same name refuses an end of the line itself.

## Consequences

- The point may end up beyond the ends of the line; add a dimension to place it.
- Together with other constraints it can flatten an outline; ADR-140 refuses that.
- The change is additive: existing files are read, solved and written unchanged, and
  no migration is needed. Older versions refuse a file with this type.
- The solver needs no new equation: the one for `symmetric` is used with the same
  point twice.
