# ADR-130: Reversed extrusions

Status: Accepted for MCAD-P17-031.
Date: 2026-12-26.

## Context

An extrusion leaves its sketch plane in one direction, chosen by the operation
and the kind of plane (ADR-128). A profile on XY could not be extruded downwards,
and a cut from a plane in the middle of a body reached only one side. The stored
format had no place for the choice.

## Decision

Add two extents next to `distance`, `symmetric` and `through_all`:

- `{"type": "reversed", "length": {...}}` is `distance` the other way;
- `{"type": "reversed_through_all"}` is `through_all` the other way, for cuts only.

"The other way" is against the direction the same extrusion would take without
it. A named length keeps driving a reversed distance.

An optional `reversed` flag was rejected. Published readers ignore unknown fields
of an extrusion, so they would build the wrong side without an error. They refuse
an unknown extent type, and the whole document with it.

The feature layer turns both extents into a forward one with the opposite
direction. Kernels refuse them, so none can build the wrong side by mistake.
Holes and ribs refuse them during validation.

`create_extrude` accepts `reversed: true` with any mode. Joins and cuts are
verified as before.

## Consequences

- The change is additive: existing files are read and written unchanged, and no
  migration is needed. Files with a reversed extrusion need this version.
- Features that require a plain distance extrusion as their base, such as reviewed
  standard holes and threads, do not accept a reversed one.
- To turn an existing extrusion round, use `set_extent`
  ([ADR-147](ADR-147-change-where-an-extrusion-runs.md)) or a patch.
