# ADR-155: Support Linux and Windows only

Status: Accepted for MCAD-P1-005.
Date: 2026-12-30.

## Context

Every push to `main` built the desktop app for macOS on Apple Silicon and Intel, and a
release tag built the CLI for both. Hosted macOS machines are scarce: a run on `main`
failed because no Apple Silicon machine became available, and the Linux smoke test that
waits for all builds was skipped. The macOS app was only built, never exercised, and
signing it needs an Apple developer account the project does not have.

## Decision

- Linux x86-64 and Windows x86-64 are the supported platforms, for the CLI and the
  desktop app. The project owner decided this.
- CI, CLI releases and signed desktop releases no longer build macOS. Pull requests,
  `main` and tags now build the same two platforms.
- Apple signing, notarization and its credentials are removed from the signed release.
- v0.3.1 is the last release with macOS archives. Published archives stay available.
  On macOS `install.sh` stops and names that version instead of failing to find a file.

This replaces the macOS parts of [ADR-005](ADR-005-desktop-release-trust.md).

## Consequences

- Users on macOS get no fixes or features after v0.3.1. Building from source may work,
  but nothing checks it.
- Bringing macOS back means restoring the removed workflow steps from Git history.
