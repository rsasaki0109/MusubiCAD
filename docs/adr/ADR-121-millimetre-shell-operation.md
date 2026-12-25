# ADR-121: Shell a millimetre copy of the body

Status: Accepted for MCAD-P17-025.
Date: 2026-12-25.

## Context

Kernel lengths are metres. With the pinned OCCT build, the shell operation gave
wrong results without an error when a feature was small (ADR-120):

- Hollow edges of about 1 mm or less were dropped. A 40 x 30 x 10 mm block with
  an open top and 9 mm walls had 11912 mm3 instead of 11736 mm3.
- Walls below about 0.8 mm gave a correct solid whose display mesh was open. At
  0.3 mm the mesh held 562.5 mm3 instead of 763.9 mm3, so STL exports of such
  shells were wrong too.

The same block modelled in millimetre units is correct in every tested case.
Thin frames, trays and sheets made by booleans and extrusions are correct in
metres, down to 0.05 mm. Only shells are affected.

## Decision

`shell_body` scales a copy of the body by 1000, shells it, and scales the result
back. Variable fillets and STEP exchange already work this way. Open faces are
still picked on the original body. Copies keep the face order, so face numbers
and face history (ADR-018) are taken by index.

Meshing and other operations are unchanged. Documents, schemas and the kernel
interface still use metres.

## Consequences

- On the test block, solids are within 0.001 mm3 and closed meshes within
  0.01 mm3 for walls from 0.05 mm and hollows down to 0.1 mm.
- Shells in existing documents that had these errors change to the correct shape
  when they are regenerated.
- Coordinates of other shells can change by floating-point rounding.
- Walls as thick as a rounded corner's radius still fail in OCCT, with an error.
