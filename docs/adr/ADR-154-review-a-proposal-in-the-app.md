# ADR-154: Review a proposal in the app

Status: Accepted for MCAD-P17-074.
Date: 2026-12-27.

## Context

AI agents and scripts change a part through a DesignPatch. `musubicad review` shows
what one does, but only from the command line and as files. A person working in the
app could not see a proposed change before it was in the document.

## Decision

- `proposal` carries out a DesignPatch in memory and reports its purpose, added and
  removed material in the four views of [ADR-152](ADR-152-compare-with-a-version-in-git.md),
  changed parameters and features, conditions, promised effects and new warnings.
- A proposal that breaks a required condition or one of its promises is shown with the
  reason and cannot be applied. Seeing why it fails is the point of the review.
- A proposal that is malformed, was written for another state of the part, or does not
  build is an error.
- Conditions the proposal drops or replaces are named with the value they would have.
  Otherwise a proposal could pass by removing the condition it breaks. Dropping one is
  allowed, since a person decides.
- The review returns the patch it judged, and exactly that patch is applied. The file
  it came from is not read again. The backend judges it again before writing, with
  document identity, revision and Undo like any other edit.
- Checking promised effects moves from the CLI to `opencad-desktop`, so
  `musubicad review` and the app give the same verdict.
- The app makes no network call and contains no AI. A proposal is pasted or opened as a
  file.

## Consequences

- Only proposals for parts are reviewed. For assemblies and drawings use
  `musubicad review`.
- A review builds the part before and after the change once each, and applying it does
  so again.
- An existing endless calculation, a chamfer beside a split flat face
  ([ADR-151](ADR-151-do-not-try-chamfers-beside-split-flat-faces.md)), can also be
  started by a proposal.
