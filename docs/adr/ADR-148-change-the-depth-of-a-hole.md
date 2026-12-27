# ADR-148: Change the depth of a hole

Status: Accepted for MCAD-P17-064.
Date: 2026-12-27.

## Context

`set_extent` (ADR-147) changes where an existing extrusion runs. A hole has the
same kind of extent, and through all has always been valid for it in the file, but
the editor offered only the number of a stored depth.

## Decision

`set_extent` also accepts `hole` and `standard_hole`. The `length_expr` of the form
is the hole's `depth_expr`. A hole takes a depth, a depth to both sides, or through
all. Reversed, two-sided and both-sided through-all extents stay refused, as they
are during validation (ADR-130, ADR-145, ADR-146). `list_features` returns `extent`
for these holes.

As for extrusions, an edit after which the hole removes nothing is refused.

A hole with a counterbore or countersink stores an explicit bore depth, not an
extent. Its seat checks depend on it, so `set_extent` refuses it.

A stored `through_all` that also has an expression is shown as that length, because
regeneration builds it so.

## Consequences

- The stored format is unchanged.
- The hole form still creates holes with a depth, verified against the original
  stock. Through all is a second step.
- A through-all hole measures the whole target body. It passes every part of the
  body in its path, not only the plate it starts in.
