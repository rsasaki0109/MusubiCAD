# ADR-153: Conditions a part must meet, in the app

Status: Accepted for MCAD-P17-073.
Date: 2026-12-27.

## Context

Documents can hold assertions, such as a largest mass, and every edit already refuses
to break a required one. In the app nobody could see them or set them, and a refusal
did not say which condition failed.

## Decision

- The app calls assertions of a part *conditions*. They stay the assertions of the
  document; the file schema and the patch schema do not change.
- `inspect_regeneration` also returns the conditions, each with its rule and the
  measured value in words. It builds the part anyway, so showing them costs no
  further rebuild.
- `conditions` plans and applies one added or removed condition through a DesignPatch,
  with document identity, revision and Undo like any other edit. The form offers a
  largest mass, an outer size and a range for a length parameter. Other kinds are
  shown and can be removed.
- Limits need units and are fixed values. The file stores numbers, so a parameter in a
  limit would silently stop following it.
- A condition that must hold is refused while the part does not meet it. As one that
  only reports it can be added, as a goal to work towards.
- Adding or removing a condition does not change the shape. Other conditions that
  already fail therefore do not stop it.
- A refused edit names each broken condition with its limit and the measured value.

Limits include the boundary, with these tolerances in the shared evaluator:

| Measure | Tolerance | Reason |
| --- | --- | --- |
| Outer size | 1e-6 m | The kernel adds 1e-7 m on each side, so a 10 mm part measured 10.0002 mm and failed "within 10 mm" |
| Parameter | 1e-9 m | Rounding |
| Mass | 1e-9 of the limit | Rounding |

Two faults in reading and writing `.ocad.d` are corrected, since both could give a
wrong verdict: removing the last assertion left the old file behind, which brought it
back on the next read; and an unreadable `graph/assertions.json` was taken as no
assertions. It is now an error.

## Consequences

- The tolerances also apply to `regen`, `patch`, `review` and assemblies. A result
  changes only within them.
- Mass uses the fixed density of 2700 kg/m³ (aluminium), as everywhere else.
- A condition is changed by removing it and adding another.
- While a required condition fails because the file was changed elsewhere, the app
  refuses other edits that do not repair it. Removing the condition is possible.
- Conditions of assemblies are not shown in the app.
