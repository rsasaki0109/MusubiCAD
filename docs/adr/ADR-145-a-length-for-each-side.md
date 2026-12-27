# ADR-145: A length for each side of an extrusion

Status: Accepted for MCAD-P17-061.
Date: 2026-12-27.

## Context

An extrusion could run one way, the other way (ADR-130), or the same length to
each side (ADR-131). A part with 10 mm above its sketch and 4 mm below it needed
two extrusions or an extra plane.

## Decision

Add one extent:

```json
{"type": "two_sided", "length": {"value_si": 0.01}, "back_length": {"value_si": 0.004}, "back_length_expr": "flange"}
```

`length` runs along the direction the same extrusion would take as a `distance`,
and `back_length` against it. `length_expr` of the feature drives `length`, as for
the other extents. The optional `back_length_expr` drives `back_length`. It is
stored inside the extent because published readers ignore unknown fields of an
extrusion but refuse an unknown extent type. A file they cannot build correctly
is therefore refused.

Both lengths have the same lower limit as other feature lengths. A length of zero
is refused; use `distance` or `reversed`.

The feature layer turns the extent into one `distance` of both lengths, and moves
the profile back by `back_length`. Kernels refuse `two_sided`, as they refuse
reversed extents. Holes and ribs refuse it during validation.

`create_extrude` accepts `back_length_expr` with any mode. It needs `length_expr`,
and cannot be combined with `reversed`, `symmetric` or `through_all`.
`set_feature_expr` accepts the field `back_length_expr` for this extent only.

## Consequences

- The change is additive: existing files are read and written unchanged, and no
  migration is needed. Files with a `two_sided` extrusion need this version.
- Features that require a plain distance extrusion as their base, such as reviewed
  standard holes and threads, do not accept a two-sided one.
- Equal lengths can be written as `symmetric` or `two_sided`. The form writes
  what was chosen.
- Through all to both sides is [ADR-146](ADR-146-cut-through-all-to-both-sides.md).
