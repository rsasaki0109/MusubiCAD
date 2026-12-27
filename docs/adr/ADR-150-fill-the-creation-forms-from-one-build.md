# ADR-150: Fill the creation forms from one build

Status: Accepted for MCAD-P17-070.
Date: 2026-12-27.

## Context

After loading or editing a document, the app asked eight commands what each
creation form can offer: hole, revolve, fillet, chamfer, shell, pattern, loft and
sweep. Each one read the file and built the same part again.

## Decision

- `inspect_document_creation_forms` reads the document once and builds its part
  once, when the first form asks for it. Every form reads that part.
- The part lives inside the request, as in
  [ADR-149](ADR-149-build-an-edited-part-once.md). Nothing is kept afterwards.
- Each form still succeeds or fails on its own. A form that fails is absent, with its
  message in `refused`. A part that cannot be built is tried once, and every form
  that needs it gives the same message as before.
- The eight separate commands remain and share the same code.
- The app uses the new command. The Agent method is
  `opencad.inspect_creation_forms`.

## Evidence

- On 84 example documents the forms and refusals equal those of the eight separate
  requests of the previous build.
- In a development build, `robot_joint_actuator` went from about 4.2 s to 0.8 s for
  the eight forms.

## Consequences

The preview, the regeneration check, the warnings and the offset plane form still
build the part themselves.

Eleven example parts could not be compared. For ten of them the kernel does not
finish the trial chamfer, with this build and with the previous one; the app does not
finish loading such a part.
[ADR-151](ADR-151-do-not-try-chamfers-beside-split-flat-faces.md) fixes this. `faceted_circular_fillet` was left out because it is slow.
