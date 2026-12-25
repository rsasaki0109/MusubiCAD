# ADR-118: Reviewed native controls for admitted chamfers

Status: Accepted for MCAD-P17-018; ADR-119 adds single vertical edges.
Date: 2026-12-25.

## Context

[ADR-117](ADR-117-reviewed-native-fillet-controls.md) gave the desktop reviewed
fillets on backend-owned edges. Chamfers use the same semantic references and
the same edges, and need the same protection against cutting the wrong one.

## Decision

Chamfers follow ADR-117 for choices, trial cut, references, review, apply and
history. The private module `edge_creation` holds that workflow once;
`fillet_creation` and `chamfer_creation` are the typed public entry points. The
UI shares `edge-controls.js` in the same way.

The request carries one distance expression. It is measured on both faces from
the original edge, so the cut is at 45 deg. Unequal distances and
distance/angle chamfers need new feature fields and are not included.

With distance `d`, a single edge of length `L` loses `d^2 L / 2`. A rectangular
perimeter of total length `P` loses `d^2 P / 2 - 4 d^3 / 3`. The first moment is
checked too. The cut faces are flat, so OCCT matches these values without the
mitre approximation of fillets.

No persisted schema or existing request changes.

## Consequences

- The limits of ADR-117 apply: no single vertical or bottom edges, no edges next
  to an earlier fillet or chamfer, no faces with holes and no plate edges below
  a higher boss.
- A distance that reaches a hole or another feature is refused.
- A mistake in the shared workflow affects both features. Each has its own
  independent integral, MCP and UI checks.
- Opening a document runs up to twenty small trial cuts.
