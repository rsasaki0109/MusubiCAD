# ADR-149: Build an edited part once

Status: Accepted for MCAD-P17-069.
Date: 2026-12-27.

## Context

Each check of an edit built the candidate part from nothing: the evidence, the
check of that kind of edit, and the native verification, which built it twice more.
Changing the count of one pattern in `robot_joint_actuator` built parts six times
per request.

## Decision

- An edit builds its candidate once, with one native kernel, and every check
  measures that part: evidence, assertions, the check of the edit, display mesh.
- The part lives inside the request. Nothing is kept between requests, so there is
  no cache to go stale. Apply builds it again after a review.
- The part before the edit is built only if a check needs it. A new count needs it
  only when a copy changes another volume than the first one.
- No check is removed or relaxed. The second native build ran the same code on the
  same input, so it could not find a difference in the design.
- `RegenerationCache` is not used here. Its key does not contain the semantic
  references or the other features used to name faces, which is not safe between a
  document and its edited copy.

## Evidence

- Tests count kernel calls: planning a new size takes one regeneration plus mass
  and bounding box.
- Plans of 411 edits on 94 example documents, 147 of them refused, are
  identical to those of the previous build, messages included.
- In a development build, the count edit above went from about 3.4 s to 0.7 s to
  review and from about 3 s to 0.7 s to apply.

## Consequences

The forms that create features still verify the written document with a separate
native build, now one instead of two. After an edit the app also rebuilds the part
for each creation form and the preview. [ADR-150](ADR-150-fill-the-creation-forms-from-one-build.md)
removes this for the forms.
