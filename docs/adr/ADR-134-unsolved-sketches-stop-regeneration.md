# ADR-134: A sketch without a solution stops regeneration

Status: Accepted for MCAD-P17-035.
Date: 2026-12-26.

## Context

When the constraints of a sketch contradict each other, or the solver does not
converge, the solver keeps the coordinates that were there before. Regeneration
ignored that result and built the part from the old coordinates. A changed size
could therefore leave the solid as it was, without an error.

## Decision

Regeneration fails if a sketch of an active sketch feature has no solution. The error
names the sketch and the reason:

> sketch 'sketch:base' cannot be solved: constraints are contradictory

Sketches with constraints are now also solved when the part has no parameters.

These are unchanged:

- Under-constrained sketches, and redundant constraints that agree, still build.
- Sketches that no active sketch feature uses do not stop the part.
- Patches are applied to a candidate, so a refused change leaves the document as
  it was.

## Consequences

- A stored part whose dimensions contradict each other no longer regenerates.
  It still loads and accepts patches. Correct the size or remove the constraint
  that cannot hold.
- A part whose dimensions name a parameter that is not defined now fails even if
  it defines no parameters at all. With at least one parameter it failed before.
  Two test fixtures that left out the parameters of their part were corrected.
- A valid sketch can fail after a large change of a size, if the solver does not
  reach the new solution from the old coordinates. This was silently wrong before.
  A change in smaller steps may succeed. ADR-135 makes this rare.
- All 96 part, assembly and drawing documents under `examples/` regenerate with
  the same result and volume as before.
- The file schema does not change.
