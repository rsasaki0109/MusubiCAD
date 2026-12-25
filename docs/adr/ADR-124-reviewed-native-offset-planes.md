# ADR-124: Reviewed native controls for offset planes

Status: Accepted for MCAD-P17-026.
Date: 2026-12-25.

## Context

Datum planes exist (ADR-035) and can be sketched on in the desktop app (ADR-102),
but could only be authored as a patch. The app could therefore draw only on the
three global planes of a new part, and lofts (ADR-123), which need outlines at
different heights, could not be started from it.

## Decision

Add one reviewed workflow that appends a `DatumPlaneFeature`. Its base is exactly
one global plane, or one datum plane that ADR-102 already admits for sketching.
The offset is a signed length expression along the base normal, with explicit
units or length parameters, and is stored as written so parameters keep driving
it. Zero is refused, because the result would only duplicate the base.

After regeneration the new frame must be the base frame moved by the offset, with
unchanged axes. The inspection returns every base with its frame, and the review
states the origin and the direction the plane faces, so the side of a negative
offset is visible before anything is written.

Apply verifies again and uses the shared DesignPatch, history and file
publication. No schema, kernel or datum change is needed.

## Consequences

- Planes, sketches and lofts can be made in the app without a patch.
- Global XZ faces -Y, so a positive offset from it moves towards -Y. The
  convention is unchanged and the review shows it.
- Tilted planes, planes on body faces and datum axes are not offered.
- The feature tree has no field for the offset of an existing plane. A length
  parameter in the offset can still be changed.
