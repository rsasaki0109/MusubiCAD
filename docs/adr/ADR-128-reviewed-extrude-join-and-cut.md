# ADR-128: Join and cut in the reviewed extrude form

Status: Accepted for MCAD-P17-029.
Date: 2026-12-26.

## Context

The feature editor (ADR-058) could create an extrusion only as a new body, while
lofts and sweeps could already join or cut (ADR-123, ADR-125). Steps, bosses,
slots and pockets therefore needed a patch.

## Decision

`create_extrude` takes an optional `mode`: `new_body`, `join` or `cut`. Without
it, requests and results are as before. Join and cut always use the part's
current body, which is the last one built.

A join or cut is checked like a loft or sweep, with the same code:

1. The extrusion is built alone. Its volume and first moment must agree within
   1e-6 of the volume with values computed from the outline: an extrusion is a
   sweep along a straight path, so `SweepShape` gives them; an ellipse has a
   closed form.
2. The overlap with the body is measured, and the result must equal the body plus
   or minus the expected change, in volume and first moment.
3. The result must be one solid with a closed display mesh and pass the
   document's assertions.

The direction does not change. An extrusion leaves its plane along the normal.
A cut runs the same way from XY, XZ and YZ, but against the normal from a custom
or datum plane, so that a plane on top of a part cuts into it. The form says so,
and so does the refusal when a cut misses the body.

The plan names the body and reports the volume added or removed. The feature
tree also returns a free ID for the next extrusion.

## Consequences

- Refused: a cut or join that changes nothing, a join that does not touch the
  body, a cut that splits it or removes all of it, and joins or cuts of closed
  cubic outlines or from sketches on body faces.
- There is no through-all length (added for cuts by ADR-129), no reversed (added by ADR-130) or two-sided direction (added by ADR-131), and no
  choice of another body. Such features can still be written as a patch.
- Later parameter changes regenerate normally and do not repeat these checks.
- No schema or kernel change is needed.
