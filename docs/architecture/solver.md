# Constraint Solver

MusubiCAD uses a numeric 2D geometric constraint solver in `opencad-solver`.

## Algorithm

1. Build residual equations from sketch constraints.
2. Compute Jacobian by central finite differences (`FINITE_DIFFERENCE_STEP = 1e-8`).
3. Iterate Gauss-Newton with Levenberg-Marquardt-style damping on `J^T J`.
4. Stop when `max(|residual|) <= SolverOptions::tolerance` (`1e-9` by
   default) or `DEFAULT_MAX_ITERATIONS` (`50`) iterations.  The final error is
   evaluated again at the returned variables, including after the last trial.

## Supported constraints (MVP)

| Constraint | Residual |
|---|---|
| Coincident | `xa - xb`, `ya - yb` |
| Horizontal | `y1 - y2` |
| Vertical | `x1 - x2` |
| Parallel | `cross(da, db) / (‖da‖‖db‖)` (`sin(angle)`, dimensionless) |
| Perpendicular | `dot(da, db) / (‖da‖‖db‖)` (`cos(angle)`, dimensionless) |
| Distance | `‖p2 - p1‖ - target` |
| Radius / Diameter | `r - target` (diameter uses `target/2`) |
| Equal | `length(a) - length(b)` for line lengths and circle/arc radii |
| Angle | `sin(angle - target)` from the normalized cross/dot products (dimensionless) |
| Midpoint | `p - (a + b) / 2` per axis (meters) |
| Symmetric | signed distance of the midpoint of `a`, `b` to the line, and projection of `b - a` onto the line direction (meters) |
| Tangent | `abs(distance(center, line)) - r` for a line and a circle or arc (meters) |
| Fixed anchor | `x - x0`, `y - y0` (first point) |

## Units

- Internal SI: meters.
- Expression parser accepts `mm`, `cm`, `m`, `in`, or bare numbers (interpreted as meters).
- Angle expressions accept `deg`, `rad`, or bare numbers (interpreted as radians);
  parameter references resolve through the angle evaluator before solving.
- Equal line-length and radius targets are all compared in internal meters; mixed
  line/radius targets are valid because both target kinds represent lengths.
- Parallel and perpendicular directions normalize the 2D cross or dot product by
  both line lengths.  Their residuals are dimensionless and therefore remain
  comparable when line lengths differ by scale.  A line at or below
  `1e-12 m` is degenerate for direction constraints and is rejected before
  solving and again before solved coordinates are committed to the sketch.

## DOF diagnostics

```
dof = n_variables - rank(J)
```

`rank(J)` uses deterministic row-normalized elimination with the shared
`RANK_TOLERANCE` (`1e-6`) threshold.  Redundant equations are counted as
`equation_count - rank(J)`, not as `equation_count - variable_count` and not
only by comparing duplicate equation values.  A non-converged system is
checked with the augmented rank test `rank([J | residual]) > rank(J)`; when it
passes and the error exceeds `tolerance * CONTRADICTION_ERROR_MULTIPLIER`
(`10`), the diagnostics report a contradictory over-constraint.  Otherwise
the result is explicitly non-convergent.  A zero-rank Jacobian is always kept
in the non-convergent category because a singular nonlinear linearization does
not prove global inconsistency.

| Status | Meaning |
|---|---|
| `Solved` | Converged, `dof <= 0` |
| `UnderConstrained` | Converged with `dof > 0` |
| `OverConstrained` | Converged with zero DOF and one or more rank-redundant equations |
| `Contradictory` | Over-constraining residual is outside tolerance and the augmented rank is larger |
| `NonConvergent` | Did not converge and no contradiction was proven |
| `Failed` | Legacy compatibility variant; new diagnostics do not emit it |

The last three give no coordinates. Part regeneration stops on them for sketches in
use ([ADR-134](../adr/ADR-134-unsolved-sketches-stop-regeneration.md)).

## Large changes

If the direct solve of a sketch fails, `solve_in_steps` moves the residuals of the
stored coordinates to zero in steps and follows the solution
([ADR-135](../adr/ADR-135-reach-large-size-changes-in-steps.md)). The result must
satisfy the original equations within the usual tolerance.

If the direct solve moved a sketch without free movement, the same steps check that
it did not jump to a mirrored shape. Where the results differ, the followed one is
used ([ADR-136](../adr/ADR-136-keep-the-side-of-a-shape.md)).

## Tolerances

| Parameter | Default |
|---|---|
| Residual tolerance | `SolverOptions::tolerance` (`1e-9`) |
| Max iterations | `SolverOptions::max_iterations` (`50`) |
| FD step | `FINITE_DIFFERENCE_STEP` (`1e-8`) |
| Damping λ | `SolverOptions::damping` (`1e-4`, adaptive) |
| Damping growth | `SolverOptions::damping_growth` (`10`) |
| Max damping | `SolverOptions::max_damping` (`1e6`) |
| Normal-equation pivot | `NORMAL_EQUATION_PIVOT_TOLERANCE` (`1e-14`) |
| Rank tolerance | `RANK_TOLERANCE` (`1e-6`) |
| Contradiction multiplier | `CONTRADICTION_ERROR_MULTIPLIER` (`10`) |
| Direction degeneracy | `1e-12 m` |
| Largest / smallest step share | `stepped::MAX_STEP` (`1/4`) / `stepped::MIN_STEP` (`1/1024`) |
| Intermediate solves, iterations each | `stepped::MAX_STEP_SOLVES` (`100`), `stepped::STEP_ITERATIONS` (`8`) |
| Damping λ of intermediate solves | `stepped::STEP_DAMPING` (`1e-8`) |

## Limitations (MVP)

- Rectangle must be expanded to points + lines before solving.
- No drag solving or redundancy decomposition (future solver work).

## Crate boundaries

- `opencad-solver`: numeric engine only, no sketch/file semantics.
- `opencad-sketch::solve`: maps `Sketch` → residuals → writes back point coords.

## Tests

```bash
cargo test -p opencad-solver
cargo test -p opencad-sketch solve::
```

## Construction entities (ADR-050)

Construction is a persisted source flag, edited through explicit DesignPatch.
Points/curves and their constraints remain in the solver; only profile detection
excludes construction lines/arcs/circles and expanded rectangle edges. Identity
is retained through flag edits. Consumer profile bindings are checked before and
after edits so a generic outer alias cannot silently move to another loop.
The guide-parameter regression solves a construction line from 40 to 50 mm
while preserving the analytic plate volume; no kernel operation was added.

## Trim/extend postconditions (ADR-051)

The planner solves a source copy to current local SI geometry and computes
analytic intersections. A caller-chosen new endpoint preserves neighbouring
source IDs; constraint removal is explicit. `solved_sketch_copy` resolves and
solves without changing source or invoking a geometry kernel. A unit-bearing
expected point effect runs the same solve after the patch, catching retained
constraints that move an apparently valid edit away from its intended point.
The effect cannot be skipped by staged-authoring verification flags. Shape
execution reuses existing kernel-neutral line/arc wire input.

ADR-052 offset planning resolves a cloned source sketch, then analytically
shifts convex line supports and arc/circle radii. Ordered convexity/one-turn,
tangent joins, closure and surviving-edge checks refuse topology changes.
No sampling or solver constraint invention is involved. The output is an
independent authored sketch with literal SI coordinates, caller-owned stable
IDs and no copied constraints. Persistent offset association remains deferred.

ADR-053 ellipses carry source semiaxis lengths/angle expressions and transient
resolved parameters. Only their centre point joins ordinary solver variables;
axes/orientation are graph-defined parameters, with no invented free radius or
axis DOF. Radius/diameter/equal-radius/tangent constraints refuse ellipse targets.
The neutral solved profile contains one exact ellipse and no sampled polygon.
New ellipse parts use strict inline unit evaluation with the existing angle
parameter naming contract. Native opaque wire recipes construct exact OCCT
elliptical prisms; Mock analytic metadata provides real volume/bounds and AGM
surface area without claiming a BREP or sampled shape.

ADR-054 projected sketches are graph-owned bindings to upstream semantic curve
IDs. Their FeatureOutput.sketch is derived, consumed through the regeneration
context and excluded from authored OcadDocument.sketches. Exact projection
maps solved source coordinates into explicit planes and transforms conics via
an analytic 2x2 covariance eigensystem. Source feature hashes invalidate the
projection/cache after edits; pure recursive resolution validates bindings
before transaction commit, with no kernel or file I/O. Cycles, ambiguity,
missing/suppressed sources, invalid/collapsed geometry and semantic vertex
identity conflicts refuse. No sampled polygon becomes an ellipse's truth.
