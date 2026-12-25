# ADR-126: Refuse unsound sweeps on every authoring path

Status: Accepted for MCAD-P17-027.
Date: 2026-12-25.

## Context

The pinned OCCT build returns a solid without an error for sweeps it cannot build
soundly (ADR-125). The reviewed workflow refuses them, but a sweep from a patch,
a later parameter edit or an existing file reached the kernel unchecked.

Measured with a round section of 2 mm radius, compared with area times length:

| Placement | Difference in volume |
|---|---|
| Section anywhere on an open or closed smooth path | about 1e-15 |
| Closed path of four sharp corners | -100 % |
| Path starting 10 mm above the section's plane | -74 % |
| Corner of 1, 0.1, 0.01 and 0.001 degrees | -8e-5, -2e-5, -2e-6, -2e-7 |

## Decision

`opencad_geometry::SweepShape`, moved from the desktop module, checks the section
and path before `SweepFeature` calls the kernel. Regeneration fails when:

- two path pieces meet at more than 1e-4 rad, including where a closed path
  returns to its start;
- the path stays more than 1 micrometre away from the section's plane;
- the tightest side of a bend keeps less than a thousandth of the bend radius;
- the sides of the sweep, or the ends of an open one, meet.

The reviewed controls use the same check. Their corner limit widens from 1e-5 to
1e-4 rad, so that coordinates rounded to a micrometre are not refused; they still
compare the volume within 1e-6.

A section may stand part way along the path. The last two checks need its
distance from the path, which is constant only when it stands square on it. For
slanted sections they are skipped: these are built as a slanted cut and stay
allowed.

## Consequences

- A document with such a sweep now fails to regenerate, with the reason, where it
  used to show a wrong solid. The file still opens, and its sketches, parameters
  and features can be edited. No schema or file changes.
- The overlap check looks along the path plane's normal, so it also refuses parts
  of an outline that would pass above each other without touching.
- Helix sweeps (ADR-025) have their own path and are not covered.
