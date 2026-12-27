# ADR-141: An outline that crosses itself stops regeneration

Status: Accepted for MCAD-P17-044.
Date: 2026-12-26.

## Context

A closed outline may cross itself after a size changes: a slot of 35 mm in a block of
30 mm leaves through the bottom. The solver is right to accept the sizes. The kernel
then built a solid in which the overlapping part counts as negative: a bow tie of
40 mm by 30 mm had a volume of about zero, and an uneven one had the difference of its
two halves. There was no error.

## Decision

After solving, check every pair of lines and arcs in each closed profile. Regeneration
fails, as in ADR-134 and ADR-140, if two of them cross and an active sketch feature
uses the sketch:

> sketch 'sketch:block' has an outline that crosses itself: 'ent:l0' and 'ent:l3' cross each other

They cross if they meet more than 1e-6 m away from the ends of both. A line that runs
into an arc by 1e-6 m or less counts as tangent, and so do two arcs. The solver leaves
errors of up to 1e-9 m, so rounded corners and slots stay valid.

Both checks now also run for parts without parameters and constraints, where nothing
is solved. Sketch edits regenerate their candidate and are refused as well.

## Consequences

- A stored part whose outline crosses itself no longer regenerates. It still loads and
  accepts patches that correct it.
- An arc of a rounded corner does not turn with its lines (ADR-133). If a line turns
  far enough into its arc, this is now refused; before, it left a small fault.
  Corners rounded since ADR-142 follow their lines.
- An outline that touches itself, or folds back along one of its lines, is not
  reported. Neither are two separate outlines that cross, such as a hole over the edge:
  each feature uses one outline, and cutting or joining them gives the exact solid
  (checked in MCAD-P17-051).
- All 96 part, assembly and drawing documents under `examples/` regenerate with the
  same result and volume as before.
- The file schema does not change.
