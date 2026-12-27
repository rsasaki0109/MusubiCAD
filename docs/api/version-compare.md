# Compare with a version in Git

MCAD-P17-072, [ADR-152](../adr/ADR-152-compare-with-a-version-in-git.md). Both requests are
read-only.

| Rust | Agent method | Tauri command |
| --- | --- | --- |
| `git_versions::list_document_versions(path)` | `opencad.list_document_versions` | `list_document_versions_cmd` |
| `version_compare::compare_document_version(path, revision)` | `opencad.compare_document_version` | `compare_document_version_cmd` |

`list_document_versions` returns `versions`, newest first and at most 50: `revision`
(full commit ID), `short`, `committed_at` (ISO 8601) and `subject`. When there are
none, `unavailable` says why: no repository or no Git, no commits, or a document that
was never committed.

`compare_document_version` compares the part on disk with the part in the commit
`revision`, a commit ID of at least 7 digits. It returns:

- `unchanged_mm3`, `added_mm3`, `removed_mm3`: exact volumes in mm³;
- `views`: `iso`, `front`, `top` and `right`, each with `png_base64` (unchanged grey,
  added green, removed red) and, if something changed, `changes_png_base64` without
  the unchanged material;
- `changes`: changed parameters and features in words, such as
  `stock_height: 10 mm → 7 mm`;
- `other_changes`: the number of further differences, for example in sketches.

It refuses assemblies and drawings, unknown commits, commits without the document,
and a comparison whose volumes do not add up.

In the app, choose a version under **Compare with a saved version** and press
**Compare**. To try it with an example:

```bash
mkdir /tmp/designs && cp -r examples/robot_joint_actuator.ocad.d /tmp/designs/
cd /tmp/designs && git init && git add -A && git commit -m "First version"
```

Open the copy, change `lower_hub_diameter` from 72 mm to 60 mm, and compare: 11178.312 mm³
are removed.

Regressions: `cargo test -p opencad-desktop --test version_compare` and
`tools/version_compare_ui_checks.mjs`.
