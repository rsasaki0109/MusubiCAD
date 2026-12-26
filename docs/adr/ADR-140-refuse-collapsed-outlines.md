# ADR-140: A collapsed outline stops regeneration

Status: Accepted for MCAD-P17-043.
Date: 2026-12-26.

## Context

Some sizes can only be met by collapsing the outline. A triangle with sides of 40 mm
and 30 mm reaches a third side of 70 mm only when it is flat. The solver reported a
solution, and the part was built as a sliver a few micrometres high, without an error.
Other constraints pulled two corners together and gave a part without volume.

The sliver is not exactly flat. Where constraints only just meet, a residual of `t`
leaves a width of about `sqrt(t * extent)`: 8 µm for a part of 70 mm at the solver's
tolerance of 1e-9 m. A foil of that thickness is a real part, so the width alone does
not tell them apart.

## Decision

After solving, look for narrow parts of each profile: lines, and closed outlines made
only of lines, with a size of at most `2 * sqrt(1e-9 m * extent)`. If there are any,
solve again from the solution with a tolerance of 1e-13. A narrow part has collapsed if
this leaves at most a tenth of its size, or at most 1e-9 m. In the tests a collapsed
outline shrank about 100 times and a 2 µm foil stayed the same.

Regeneration then fails, as in ADR-134, if an active sketch feature uses the sketch:

> sketch 'sketch:base' has no usable shape: its outline is flat, so its sizes cannot be met together

Edits in the sketch editor, the Agent API and MCP regenerate their candidate, so they
are refused as well, also before an extrusion uses the sketch. A sketch that is stored
flat can be repaired by one edit that gives it a shape again.

## Consequences

- A stored part with a collapsed outline no longer regenerates. It still loads and
  accepts patches that correct it.
- Outlines with arcs are only checked for lines without length. Construction geometry
  and open chains are not checked for width.
- An outline that crosses itself, or folds back on part of its length, is not detected.
  ADR-141 adds the first.
- Sketches without narrow parts are not solved again.
- All 96 part, assembly and drawing documents under `examples/` regenerate with the
  same result and volume as before.
- The file schema does not change.
