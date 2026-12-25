# ADR-119: Semantic roles for vertical corner edges

Status: Accepted for MCAD-P17-024.
Date: 2026-12-25.

## Context

Edge references had roles only for edges at the top of a body (`top@+y` and so
on). Rounding the four upright corners of a plate is common, but no reference
could name them, so ADR-117 and ADR-118 could not offer them.

## Decision

A vertical corner edge has the role `<x side>@<y side>`: `+x@+y`, `-x@+y`,
`+x@-y` or `-x@-y`. The x side always comes first. As in `top@+y`, the two parts
name the outer sides that meet at the edge.

An edge has this role when it is straight, parallel to global Z, and both ends
lie within 1 um of the two sides of the body's bounding box. The position is
measured on the body that the feature cuts, so the role follows changes in size.

The role must name exactly one edge. If a slot splits a corner, or the corner is
missing, a fillet or chamfer with that reference fails. No longest or nearest
edge is used instead.

Kernel edge discovery reports these edges along with the top edges. Fillet and
chamfer creation add the selection `{"type": "vertical_edge", "corner":
"+x+y"}`, with the same trial cut, volume and first-moment checks. The size limit
is the smaller of the body's x and y extents.

The role is stored in the existing free-text `role` field, so the document
schema does not change. Older versions read the document but refuse to
regenerate the feature, because they find no edge with that role.

## Consequences

- The four corners of a plate can be cut one by one, also below a higher boss.
- Each cut is one feature with one reference. A single feature for all four
  corners needs references to several edges and is not included.
- Corners of rotated or non-rectangular outlines, inner corners, bottom edges
  and edges along other axes still have no role.
- After a corner is cut, the top edges next to it are no longer sharp from end
  to end, so they are not offered.
- The analytic and synthetic Mock kernels do not report these roles.
