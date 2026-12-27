# ADR-146: Cut through all to both sides

Status: Accepted for MCAD-P17-062.
Date: 2026-12-27.

## Context

A cut through all follows the body (ADR-129), but only on one side of its sketch
plane. A bore from a plane in the middle of a part needed two cuts, or a length
that had to be kept large enough by hand.

## Decision

Add the extent `{"type": "through_all_both_sides"}`, for cuts without
`length_expr` only. A new extent type makes older readers refuse the document
instead of cutting one side.

At regeneration the feature layer measures the target body from the sketch plane
in both directions, with the margin of ADR-129, and turns the extent into the
`two_sided` lengths of ADR-145. Kernels refuse the stored extent. Holes and ribs
refuse it during validation.

`create_extrude` writes it for `through_all` together with `symmetric`, which was
refused before. `reversed` and `back_length_expr` still cannot be combined with it.

## Consequences

- The change is additive: existing files are read and written unchanged, and no
  migration is needed. Files with such a cut need this version.
- If the body lies on one side of the plane only, the result is the same as a cut
  through all to that side.
- Holes still run one way.
