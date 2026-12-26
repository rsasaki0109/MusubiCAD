# ADR-138: Angles that keep their direction

Status: Accepted for MCAD-P17-040.
Date: 2026-12-26.

## Context

The solver accepts an `angle` constraint also when the line points the opposite way.
From a corner drawn at 60 degrees, a parameter change to 170 degrees gave a corner of
10 degrees on the other side, without an error.

Existing files may depend on this: an author who took the lines in the other order got
a usable shape. Such files cannot be told apart from correct ones once a parameter has
changed.

## Decision

Add the constraint type `directed_angle` with the fields of `angle`. Its residual is
the difference to the wanted angle in radians, between −π and π, so only the wanted
direction satisfies it. The sketch form `angle` (ADR-137) now stores this type.

`angle` keeps its meaning and is never rewritten.

A flag on `angle` was rejected. Published readers would ignore it and could turn a line
around without an error. They refuse an unknown constraint type, as with ADR-130.

## Consequences

- Angles set in the sketch editor follow their parameter from just above 0 to just
  below 180 degrees. Forms that ADR-137 refused for being far away are now accepted.
- The change is additive: existing files are read, solved and written unchanged, and
  no migration is needed. Files with a `directed_angle` need this version.
- In a patch, prefer `directed_angle` and give the angle from `line_a` to `line_b`,
  counterclockwise. A wrong order of the lines then shows at once.
