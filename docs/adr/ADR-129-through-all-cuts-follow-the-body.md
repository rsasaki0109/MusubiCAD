# ADR-129: Through-all cuts follow the body

Status: Accepted for MCAD-P17-030.
Date: 2026-12-26.

## Context

The stored extent `through_all` has existed since the first extrusions, but the
kernel built a prism of exactly 1 m. A cut in a longer part stopped there without
an error. Ellipses refused the extent. The extrude form (ADR-128) did not offer
it, so a hole needed a length larger than the part, which could become too short
when a parameter changed.

## Decision

For a cut, the feature layer turns `through_all` into a distance before it calls
the kernel. The distance runs from the sketch plane to the farthest corner of the
target's bounding box along the cut, plus 0.1 % and 1 mm, so the end of the prism
never lies on a face. It is computed again at every regeneration. Holes use the
same path.

`create_extrude` accepts `through_all: true` for a cut, in place of `length_expr`.
The plan is checked as in ADR-128, with the computed length.

## Consequences

- Cuts through parts longer than 1 m, and elliptical cuts, are now complete.
  Existing documents that were cut short change to the full cut.
- The cut still runs one way from its plane. A plane in the middle of a body cuts
  only one side. ADR-130 adds the other way.
- `through_all` is still not useful for a new body or a join: the kernel's fixed
  length remains there, and the form does not offer it.
- The stored format does not change.
