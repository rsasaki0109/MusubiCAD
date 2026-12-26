# ADR-135: Reach large size changes in steps

Status: Accepted for MCAD-P17-036.
Date: 2026-12-26.

## Context

The sketch solver starts from the stored coordinates. When a size changed a lot, it
sometimes missed a solution that exists, and could even report the constraints as
contradictory. Since ADR-134 such a change is refused.

## Decision

If the direct solve of a sketch fails, `opencad_solver::solve_in_steps` follows the
solution while the residuals of the stored coordinates shrink evenly to zero. A
dimension then passes through its intermediate values. Steps start at 1/4 of the
change, become smaller where a step fails, and stop at 1/1024 or after 60 solves.

The result is accepted only if it satisfies the original constraints within the
usual tolerance (`1e-9`). Otherwise the status and coordinates of the direct solve
stay as they were.

## Consequences

- Sketches that solved before give the same coordinates as before.
- Of 20,000 random changes of a quadrilateral, with sizes changing up to
  100-fold, 405 failed before and 4 fail now. These are refused, as
  before; a change in smaller steps may succeed.
- Reporting a real contradiction takes about twice as long.
- When the direct solve succeeds, it can still find the mirrored solution of a
  dimensioned shape after a large change. This decision does not change that.
- Assembly mates are solved as before. The file schema does not change.
