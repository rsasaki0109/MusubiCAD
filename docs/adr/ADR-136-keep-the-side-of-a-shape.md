# ADR-136: Keep the side of a shape when sizes change

Status: Accepted for MCAD-P17-037.
Date: 2026-12-26.

## Context

Lengths do not say on which side of a line a point lies, so most dimensioned shapes
have a mirrored solution with the same sizes. After a large change, the direct solve
could jump to it. The part then had a wrong shape, without an error.

## Decision

If a direct solve had to move a sketch that is not free to move, the solution is also
followed in steps from the stored coordinates (ADR-135):

- If both results agree within 1e-6 m, the direct one is used. Its coordinates are
  the same as before this change.
- If they differ, the followed one is used, because it is reached without jumping.
- If no path is found, the direct one is used.

An intermediate solve may now take 8 iterations instead of 20, and there may be 100
of them instead of 60. A solve that needs more has left the path.

## Consequences

- Random changes of a fully dimensioned quadrilateral gave these mirrored shapes:

  | Sizes change up to | Cases | Before | Now |
  |---|---|---|---|
  | 5-fold | 6,000 | 7 | 0 |
  | 20-fold | 6,000 | 158 | 0 |
  | 100-fold | 6,000 | 430 | 16 |

- The side in the stored coordinates decides. A part that relied on a jump to the
  other side changes its shape. No document under `examples/` does.
- Under-constrained sketches are solved as before. They have a warning.
- A sketch that has to move takes about twice as long to solve.
- Assembly mates are solved as before. The file schema does not change.
