# ADR-133: Round sketch corners

Status: Accepted for MCAD-P17-034.
Date: 2026-12-26.

## Context

To round a corner on the canvas, the user had to work out the arc's centre, shorten
both lines and constrain the result. Dimensions that measured the old corner were
lost on the way.

## Decision

The sketch form `{"operation": "round_corner", "id", "corner", "radius"}` replaces
the point `corner`, which exactly two ordinary lines share, with an arc that
continues both. It is the only operation in its edit and expands to existing patch
operations. `inspect_sketches` lists the admitted points and a free ID in
`corner_targets`.

There are two results:

- If nothing measures the corner or the two lines, the lines end at the arc and the
  corner point is removed.
- Otherwise the original lines stay, as construction geometry with all their
  constraints, and new lines run to the arc. The arc's ends are held on the
  original lines with `horizontal`, `vertical` or `parallel`. These equations know
  on which side the arc lies; a tangent constraint to the original line does not,
  and the arc could jump across it when a dimension changes.

A `radius` constraint holds the arc, and may name a parameter. A `tangent`
constraint is added for each line whose direction nothing else fixes. Where the
direction is fixed, it would be redundant.

The candidate is solved before it is offered. If any point other than the removed
corner would move by more than 1e-7 m, the edit is refused.

## Consequences

- A fully constrained sketch stays fully constrained, and its dimensions keep
  driving the outline.
- Arc angles are authored values (ADR-021). If a later change turns one of the
  lines, for example through an angle parameter, the arc does not turn and small
  corners appear at its ends. ADR-142 lets arcs between lines that can turn follow
  them.
- A later change can leave less room than the radius needs. The outline then
  crosses itself. ADR-141 refuses this.
- A corner is refused when its outline is already used by a feature, because
  feature inputs may not change under it (ADR-109). Round it first, or use a fillet
  on the solid.
- Corners between a line and an arc, corners joined only by a `coincident`
  constraint, and points that follow a parameter through their coordinates in a
  sketch that is not fully constrained are refused.
- The file schema does not change.
