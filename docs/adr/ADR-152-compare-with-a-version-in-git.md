# ADR-152: Compare a part with a version in Git

Status: Accepted for MCAD-P17-072.
Date: 2026-12-27.

## Context

Documents are files in Git, and [ADR-115](ADR-115-material-comparison-preview.md) can
show added and removed material between two files. In the app neither was visible:
seeing what changed since the last commit needed the command line and a checkout of
the old version.

## Decision

- `git_versions` lists the last 50 commits that changed a document and reads the
  document from Git objects at one of them. Working files, index and branches are
  not touched, and nothing is fetched.
- `version_compare` compares that version with the file on disk, using the exact
  booleans of ADR-115. It returns the three volumes, four fixed views, the same views
  without unchanged material, and the changed parameters and features in words.
- The comparison code moves from the CLI to `opencad-desktop`, so the CLI preview,
  the Agent API and the app share it. So does the reading of a document from Git, which
  the merge driver also uses.
- A version is given by its commit ID only. Branch names and options are refused, so
  text from a request cannot reach git as an option.
- A document without versions is not an error: the reason is returned and shown.
- The app calls the installed `git`. No Git library is added.

## Consequences

- Only parts, `.ocad.d` or `.ocad`, are compared. Assemblies and drawings are refused.
- Versions from before a file was renamed or moved are not listed.
- The views are pictures and cannot be turned. A change inside the part shows with
  "Only the changes".
- Each request builds both parts again.
