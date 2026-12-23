# ADR-115: Material comparison preview

Status: Accepted

Roadmap: MCAD-P15-012

## Context

A semantic diff says which dimensions changed, and a mass delta says by how
much. Neither shows where material appeared or disappeared, and two separate
previews leave the reader to spot the difference.

## Decision

1. `musubicad preview <after> <png> --compare <before>` draws unchanged
   material grey, added material green and removed material red. Agent API
   `opencad.preview_document` and MCP `preview_document` take the same option as
   `compare_to`.
2. The regions are exact solid booleans of the two regenerated bodies:
   `after ∩ before`, `after − before` and `before − after`. They are not a mesh,
   pixel or parameter comparison. Bodies are compared in model coordinates.
3. `GeometryKernel::boolean_pieces` returns every solid piece of a boolean, or
   none. `boolean` keeps requiring exactly one solid, because features depend on
   that refusal. The default implementation refuses, so the Mock kernels do not
   invent geometry.
4. The comparison fails closed. Unchanged + added must equal the new part's
   volume, and unchanged + removed the old part's, within a relative tolerance
   of 1e-6 of the larger part. Otherwise an error is returned and no image.
5. The summary reports the three volumes in mm³.

## Consequences

- Nothing is written to either document, and nothing is serialized in `.ocad`.
- Only parts are supported. Assemblies and drawings are refused, as is combining
  the option with an exploded view.
- A part that moved as a whole shows as removed and added, not as a motion.
- Volumes below the kernel's tolerance are not reported.
