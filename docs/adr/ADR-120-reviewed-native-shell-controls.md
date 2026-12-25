# ADR-120: Reviewed native controls for admitted shells

Status: Accepted for MCAD-P17-016.
Date: 2026-12-25.

## Context

Shell features exist (ADR-017), but could only be authored as a patch. On small
features the pinned OCCT build returns wrong results without an error:

- When the hollow is about 1 mm or less in one direction, short edges are
  dropped and the volume is wrong. On a 40 x 30 x 10 mm plate, an open top with
  9 mm walls gives 11912 mm3 instead of 11736 mm3.
- The display mesh of walls below about 0.8 mm is not closed. A finer deflection
  does not help.

The same shapes are correct when modelled in millimetre units. Lengths in this
project are metres, so OCCT sees very small numbers.

## Decision

Offer shells only where the result can be predicted exactly. The body must be an
upright box, optionally with rounded vertical corners. It is recognised from its
corner points and then proved by face count, volume and first moment. Holes,
steps, chamfers and drafts are not offered.

The request names open faces by body side (`top`, `bottom`, `+x`, `-x`, `+y`,
`-y`) and gives one inward thickness with units or a length parameter. Face
numbers and coordinates are not accepted. A box with rounded corners opens only
at the top and bottom.

The plan adds one `ShellFeature` and any missing semantic face references. It is
accepted only if the regenerated body

- has the volume and first moment of the box less the inset hollow, within 1e-7
  of the box volume;
- keeps its outer size within 10 nm;
- has a closed display mesh and passes the document's assertions.

This refuses both OCCT problems above. Review never writes. Apply verifies again
and uses the shared DesignPatch, history and file publication.

## Consequences

- Holes and other cuts must be made after the shell.
- Later parameter changes regenerate through the ordinary feature path, which
  does not repeat the volume check. A change that leaves a hollow of about 1 mm
  or less can therefore still give a wrong solid. The kernel problem needs its
  own fix, because thin parts made in other ways have the same mesh problem.
- Sealed shells, outward or uneven walls and other body shapes are not offered.
