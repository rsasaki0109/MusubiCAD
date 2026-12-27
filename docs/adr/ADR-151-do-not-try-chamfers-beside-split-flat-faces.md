# ADR-151: Do not try chamfers beside split flat faces

Status: Accepted for MCAD-P17-071.
Date: 2026-12-27.

## Context

The chamfer form finds the edges it can offer by cutting a small trial chamfer. On
ten example parts the native kernel never finished that trial, so the app never
finished loading them: boxes imported as triangles, and robot arm parts made by
joining round hubs to a bar.

These parts have flat faces split by an edge that does not change the shape. If such
an edge meets the chamfered edge, the kernel fails at some distances, never finishes
at others (for example 0.12 mm on a 10 x 20 x 30 mm box), and works at larger ones.
The native call cannot be interrupted.

## Decision

- The geometry kernel reports `flat_face_splits`: edges between two faces whose
  sampled boundaries lie in one plane within 1e-6 m.
- The chamfer form does not try or offer an edge that touches the end of a split
  within 1e-6 m. For a face outline, any split that ends in the plane of the face
  counts.
- The same rule applies when a chamfer is planned or applied through the form's API,
  since a distance that works may hang after a later change.
- Fillets are unchanged. On two affected parts, trials at three radii all
  finished.

## Alternatives

- Merging split faces first would allow these chamfers, but renumbers faces that
  existing references use. It needs its own decision.
- A time limit needs a separate process for the kernel.

## Evidence

- The ten parts now answer in 0.2 s or less.
- On 84 other example documents every form offers the same as before.

## Consequences

Regeneration is unchanged: a chamfer feature written directly in a patch or a file,
on such an edge, can still run without end.
