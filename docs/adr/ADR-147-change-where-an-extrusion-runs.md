# ADR-147: Change where an extrusion runs

Status: Accepted for MCAD-P17-063.
Date: 2026-12-27.

## Context

`create_extrude` offers a direction, two lengths and through all. After creation
only the lengths could be edited. Any other change needed a hand-written patch, or
removing the extrusion and everything that depends on it.

## Decision

Add the operation `set_extent` to the feature editor, with the extrusion's ID and
one `extent` object. Its fields are those of `create_extrude` and go through the
same checks. They replace the whole extent: a field that is left out is off.
`list_features` returns `extent` for each extrusion, so a form can start from the
current values. Sending them back unchanged changes nothing.

The edit becomes one `replace_feature_definition` operation with the outline, the
operation and the target body unchanged. Later features are regenerated on the
candidate before it can be applied, as for other edits.

A join or cut that leaves its target's volume the same, to one part in 10⁹, is
refused. Such an extrusion regenerates without an error, but turning a cut round
can leave it in the air.

Changing a cut into a join, or the outline, is not included. Both can move the
references that later features use.

## Consequences

- The stored format is unchanged.
- [ADR-148](ADR-148-change-the-depth-of-a-hole.md) extends the operation to holes.
- The volume check covers the edited extrusion. It does not predict the exact
  solid, as the plan of a new join or cut does.
