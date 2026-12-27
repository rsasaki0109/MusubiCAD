# ADR-131: Symmetric lengths stay symmetric

Status: Accepted for MCAD-P17-032.
Date: 2026-12-26.

## Context

The stored extent `symmetric` runs its length to **each** side of the sketch
plane, so the solid is twice as long. When `length_expr` was also present, every
regeneration replaced the extent with a one-way `distance`. The solid lost one
side, and half its volume, without an error. The same happened to holes with
`depth_expr` and ribs with `length_expr`.

## Decision

An evaluated length replaces only the length of the stored extent. `symmetric`
and `reversed` keep their kind. `through_all` with an expression still becomes a
one-way distance, as before.

`create_extrude` accepts `symmetric: true` with any mode. The length goes to each
side, as in the stored extent. It needs `length_expr` and cannot be combined with
`reversed` or `through_all`. Joins and cuts are verified as in ADR-128. The
feature tree now offers the length of a symmetric extrusion or hole for editing.

## Consequences

- The stored format is unchanged. Existing documents that combine `symmetric`
  with an expression change to the two-sided solid at the next regeneration.
- Older versions read files made this way without an error and build one side.
  This is their existing defect. A new extent type would make them refuse, but
  would leave two spellings of the same shape.
- Two different lengths are a separate extent ([ADR-145](ADR-145-a-length-for-each-side.md)).
  Through all to
  both sides is [ADR-146](ADR-146-cut-through-all-to-both-sides.md).
