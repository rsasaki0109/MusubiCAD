# ADR-125: Reviewed native controls for admitted sweeps

Status: Accepted for MCAD-P17-015.
Date: 2026-12-25.

## Context

Sweep features exist (ADR-023), but could only be authored as a patch.
Measurements of the pinned OCCT build, with a round pipe of radius 5 mm, showed
that the kernel is exact on smooth paths and silent about bad ones:

| Path or section | Native volume compared with area times length |
|---|---|
| Lines and smooth arcs, sizes from 0.1 to 1000 times | equal to about 1e-15 |
| One square corner | half, without an error |
| Section tilted by 45 degrees | 0.71 times, without an error |
| Section 10 mm away from the path's start | 0.24 times, without an error |
| Bend radius of 3 mm, or a path that crosses itself | equal, but the solid overlaps itself |

## Decision

Offer pairs of sketches: a closed outline of lines, arcs or a circle, and a
second sketch whose lines and arcs form one open chain. The path must start on
the outline's plane, at a right angle to it. The outline need not be centred on
the path.

The plan refuses:

- corners of more than 1e-5 rad between path pieces (1e-4 rad since ADR-126);
- bends whose tightest side keeps less than a thousandth of the bend radius;
- sweeps whose sides or ends meet. Both sides and both end faces are drawn as one
  outline in the path plane, which must not touch itself.

It then predicts the volume and first moment exactly, with Pappus' theorem on
every piece, and the kernel's solid must agree within 1e-6 of the volume. Joins
and cuts are verified as for lofts (ADR-123); that code is now shared. The result
needs a closed display mesh and must pass the document's assertions.

Review never writes. Apply verifies again and uses the shared DesignPatch,
history and file publication. No schema or kernel change is needed.

## Consequences

- The overlap check looks along the path plane's normal, so it also refuses an
  outline whose parts would pass above each other without touching.
- Closed and 3D paths, twist, scale and guide rails are not offered.
- Sweeps authored as patches, and later parameter changes, use the ordinary
  feature path. ADR-126 adds the refusals there, without the volume comparison.
- Pieces of a path must share end points. Lines and arcs drawn with the pointer
  get their own points, so a path of several pieces needs point IDs typed into
  the sketch form, a patch or an agent. A single line or arc can be drawn.
