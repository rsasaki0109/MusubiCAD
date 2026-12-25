# ADR-117: Reviewed native controls for admitted fillets

Status: Accepted for MCAD-P17-017; ADR-119 adds single vertical edges.
Date: 2026-12-25.

## Context

Constant-radius fillets have existed as features for a long time, but the
desktop could not create one. ADR-058 and ADR-102 require backend-owned
choices, a reviewed DesignPatch and shared history for any new control. The
UI must not guess which edge a click meant or hold kernel edge numbers.

A volume check alone is not enough: MCAD-P17-023 found that a fillet on the
wrong, parallel edge removes the same volume.

## Decision

The backend lists what can be rounded on the current body, bound to the
document identity and revision:

- `top_edge`: the longest straight edge at the top of the body on its +x, -x,
  +y or -y side, if it is unique and lies on the outer side;
- `face_perimeter`: all four edges of an outer rectangular face.

Both map to existing semantic references, `top@<side>` for edges and the face
role for faces. No new role, feature or schema is added.

A choice is offered only after a trial fillet of 1% of the radius limit on the
real kernel removes the exact expected material. The trial body is discarded.
This excludes edges next to an earlier fillet, oblique walls and faces with
holes without a separate list of shapes.

The request names the selection, a radius expression and a feature name. It
never carries coordinates, lengths or kernel numbers. The radius needs units
or a length parameter and stays a live expression.

Plan reuses a reference to the same edge or face if the target feature already
owns one without a cached fingerprint, and otherwise adds one in the same
patch. It then regenerates the authored feature, not the trial, and requires:

- the exact removed volume;
- the exact first moment, which fixes where material was removed;
- unchanged outer bounds, a closed display mesh and the required assertions.

With radius `r`, a single edge of length `L` loses `(1 - pi/4) r^2 L`. A
rectangular perimeter of total length `P` loses
`(1 - pi/4) r^2 P - 4 r^3 (5/3 - pi/2)`, because neighbouring rounds meet in a
mitre. The tolerance is 1e-5 of the removed volume plus 1e-10 of the body.
OCCT approximates the mitres to about 4e-6.

Apply plans again from the current source, uses the shared transaction and
rechecks file identity and revision before writing. Tauri, Agent and MCP call
the same three functions.

## Consequences

- A radius that reaches a hole or another feature is refused, even where the
  kernel could build a shape, because the removed volume no longer matches.
- Vertical and bottom edges have no edge role. They can be rounded only with a
  whole face. Single vertical edges need new roles and a separate decision.
- "Top" is the highest point of the body. With a boss on a plate, the plate's
  own edges are not offered.
- The analytic Mock cannot round edges and offers nothing.
- Opening a document runs up to ten small trial fillets.
