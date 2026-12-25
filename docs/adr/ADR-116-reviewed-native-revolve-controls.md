# ADR-116: Reviewed native controls for admitted revolves

Status: Accepted for MCAD-P17-013.
Date: 2026-12-25.

## Context

ADR-112 gave rectangular revolves the same exact geometry in the analytic Mock
and native OCCT. The desktop could still not create one, so bushings and rings
needed an authored patch. ADR-058 and ADR-102 require backend-owned admission,
a reviewed DesignPatch and shared history for any new control.

## Decision

The backend lists every rectangle/axis pair that ADR-112 admits, bound to the
current document identity and revision. A pair joins one closed profile of an
active, uniquely owned sketch on a global plane with one of:

- a global axis through the origin, in either direction;
- an existing active datum axis.

The request names the profile, the axis, a feature name and an angle
expression. It never carries coordinates, radii or kernel handles. The angle
needs explicit units or an angle parameter, is above 0 and at most 360 deg,
and is right-handed about the axis direction. The reversed global axes choose
the other side for partial turns. A datum axis stays a live `axis_feature`
dependency.

Creation is offered only while the part has no body. A `NewBody` revolve would
otherwise replace the active body instead of combining with it. Join and Cut
revolves need their own geometry admission and are not included.

Plan appends one `RevolveFeature` through `AddFeature` and compares the real
kernel body with the exact annular-sector volume, centre of mass and world
bounds. It also requires a closed display mesh and the required assertions.
Apply replans from the current source, uses the shared transaction and
rechecks file identity and revision before writing. Tauri, Agent and MCP call
the same three functions. No persisted schema changes.

### Solved corners

Constraint solving leaves corners up to about 0.2 nm from an exact rectangle.
ADR-112 admits no such gap, so profiles driven by parameters would disappear
after an edit. Listing and measuring therefore use the rectangle aligned with
the sketch axes when every edge is within the existing 1 nm position
tolerance. The allowance in the volume and centre comparison is derived from
the actual corner displacement and is zero for exact corners. Source and
kernel input keep the solved corners. The analytic Mock still refuses such
input; native OCCT creates it.

### Angle expressions

Regeneration evaluated `angle_expr` of a revolve with length units, while
validation used angle units. A literal such as `90 deg` became 90 rad and was
refused, and a small literal such as `1 deg` became 1 rad. Named angle
parameters were not affected. Regeneration now uses the angle evaluator.

## Consequences

- Rectangles that touch or cross the axis, curved or oblique outlines, custom,
  face and datum sketch planes, and near-full partial turns stay refused.
- Native sweeps well below 1 deg can miss the volume check and refuse. The
  tolerance is not relaxed for them.
- Changing sources, form fields, view or document discards a review, including
  one still in flight.
