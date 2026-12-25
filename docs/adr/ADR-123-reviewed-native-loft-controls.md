# ADR-123: Reviewed native controls for admitted lofts

Status: Accepted for MCAD-P17-014.
Date: 2026-12-25.

## Context

Loft features exist (ADR-022), but could only be authored as a patch. With three
or more sections OCCT makes one smooth surface instead of straight walls. When
sections are out of order it returns a solid with negative volume, and uneven
spacing can make the surface overshoot below its first plane. Neither is an
error.

Measurements of the pinned OCCT build showed how the smooth surface is made. For
up to five sections it is a single polynomial through them. Its parameters are
proportional to the distance between consecutive sections: the root sum of
squares over matching control points. For polygons these are the corners, one of
them counted twice; for a circle they are the 12 points of OCCT's polynomial
circle.

## Decision

Offer outlines whose loft can be predicted from the sketches alone: full circles,
or convex straight-sided polygons with the same number of corners and parallel
sides. Their planes must be parallel. The inspection puts outlines that fit
together in one group and gives their height.

The request lists two to five outlines of one group in order from one end to the
other, and a mode. `new_body` is offered while the part has no body; `join` and
`cut` use the current body.

The plan predicts the polynomial solid and refuses if it does not climb steadily
or if a side or radius would vanish. The kernel's loft must then have the
predicted volume and first moment, within 1e-6 of the volume plus an allowance of
5 nm on the radius for circles, because OCCT's circles were measured up to 1.5 nm
off.

For `join` and `cut` the overlap with the body is measured by a separate
intersection. The combined body must equal the body plus or minus the parts,
within the same allowance plus 1e-9 of the body, and the loft must change it.
The result needs a closed display mesh and must pass the document's assertions.

Review never writes. Apply verifies again and uses the shared DesignPatch,
history and file publication. No schema or kernel change is needed.

## Consequences

- The prediction depends on how this OCCT version places its parameters. If that
  changes, three-section lofts are refused rather than accepted wrongly, and the
  tests fail.
- Later parameter changes regenerate through the ordinary feature path, which
  does not repeat the prediction.
- Mixed outlines, outlines with arcs, tilted planes, planes on body faces and
  straight walls through three or more sections are not offered.
- The desktop app cannot create offset planes yet. Outlines on them must come
  from a patch, an agent or an existing file.
