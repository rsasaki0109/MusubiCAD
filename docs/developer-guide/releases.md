# CLI releases

MusubiCAD CLI releases are built entirely by `.github/workflows/release.yml`. Do not upload local
binaries manually.

The Tauri desktop shell has a separate [`Desktop` workflow](../../.github/workflows/desktop.yml).
It builds and uploads unsigned, versioned installer/archive artifacts for Windows x86-64, Linux
x86-64, macOS Apple Silicon, and macOS Intel on `main`, version tags, and manual dispatch. Pull
requests build Linux and Windows, including actual Windows native UI validation. The exact artifact names, bundle formats, and checksum verification are documented in
the [desktop distribution quick start](desktop-releases.md). Desktop artifacts are not published
by the CLI `publish` job. Credential-gated Windows Authenticode, macOS signing/notarization, and
desktop release publication are isolated in the separate
[`Desktop signed release` workflow](../../.github/workflows/desktop-signed-release.yml), with the
current CI verification status tracked by `MCAD-P1-004`.

## Release contract

- The tag must be exactly `v` followed by the `opencad-cli` Cargo package version.
- The tagged commit must be reachable from `main`.
- Linux x86-64, Windows x86-64, macOS Apple Silicon, and macOS Intel must all build.
- Each native binary must report the expected version, regenerate the bracket through OCCT, and
  produce the expected `80 mm → 100 mm` semantic and geometry diff before it is packaged.
- Linux additionally generates the complete visual review against Mesa Vulkan. GitHub's headless
  macOS runners do not expose a Metal adapter, so macOS rendering requires a machine with a GPU.
- Every archive includes `LICENSE`, `README.md`, `QUICKSTART.md`, the bracket `.ocad.d` document,
  and its review DesignPatch.
- The release contains a generated `SHA256SUMS` file covering all four archives.

Pull requests that change the release inputs build and smoke-test Linux and Windows archives and cannot
publish a release. Version tags run the complete build matrix. Non-Linux compile breakage is caught
on `main`, where the Desktop workflow builds every platform. In all three workflows, a newer push
to the same pull request cancels its running checks. The `publish` job receives `contents: write` only for a matching tag run after every build
passes.

## Publish a version

1. Update the workspace version and changelog material in a normal task PR.
2. Verify that the workspace crates, CLI, desktop package, Tauri
   configuration, both lockfiles, and intended tag agree:

```bash
python tools/test_release_version.py --tag v0.4.0
```

3. Wait for CI and every Desktop platform build to pass on `main`.
   Review the [v0.4.0 release notes](../releases/v0.4.0.md). The complete CLI
   Release matrix runs after the tag; PR archive checks cover Linux and Windows.
4. Create and push an annotated version tag:

```bash
git switch main
git pull --ff-only
git tag -a v0.4.0 -m "MusubiCAD CLI v0.4.0"
git push origin v0.4.0
```

5. Verify the GitHub Release has four platform archives and `SHA256SUMS`.
6. Download at least one archive, verify its checksum, and run the commands in `QUICKSTART.md`.

The CLI binaries remain unsigned. CLI signing is outside the desktop trust policy; the workflow
must not imply that a CLI checksum is a publisher signature. Desktop trust scope and the required
protected environment are documented in [desktop-releases.md](desktop-releases.md).

## Reproducible editing tutorial gate

Every native CLI archive includes `EDITING-TUTORIAL.md`,
`tools/run_editing_tutorial.py`, `examples/ellipse_plate.ocad.d` and
`examples/agent/editing_tutorial.json`. Release CI extracts the actual archive
and runs the tutorial with its packaged executable before artifact upload.
The tutorial uses real MCP/Agent, requires no model/GPU and checks native
analytic volume/dimensions, review/refusal/source identity and Undo/Redo.
It does not prove actual Codex/Cursor/Gemini client registration or interaction.

Published v0.2.0: [exact source/gate/asset/downloaded verification and host scope](../plans/cli-release-v0.2.0-evidence.md).


## Flexible assembly tutorial gate

P15-006 additionally packages `ASSEMBLY-TUTORIAL.md`,
`tools/run_assembly_tutorial.py`, its shared editing transport,
`examples/agent/assembly_tutorial.json` and both complete parent-context
mechanisms with nested part assets. The archive contract requires these inputs
and executes both tutorials with the extracted native executable before upload.
Release pull requests test Linux and Windows; version tags test all four native
platforms. The published v0.2.0 archive predates this gate; do not infer a new
publication from local packaging or PR artifacts. No client-host evidence or
maturity increment is assigned by this packaging task.


The immutable v0.3.0 tag failed its Windows packaged tutorial and was not an
official publication. See [the failed gate evidence](../plans/cli-release-v0.3.0-evidence.md).
Do not replace the tag or upload local binaries to bypass its failed gate.
The recovered v0.3.1 candidate still requires every tag gate and independent
official download verification before publication can be reported.


Published v0.3.1: [exact source, native gates, official assets and independently
downloaded tutorial verification](../plans/cli-release-v0.3.1-evidence.md).
Both archive tutorials passed on all four native tag platforms; this does not
provide additional Cursor/authenticated Gemini evidence or desktop signatures.

v0.4.0 is prepared by MCAD-P15-011: versions agree and the
[release notes](../releases/v0.4.0.md) are merged. MCAD-P15-017 extends the
notes with MCAD-P15-012 to P15-016, and MCAD-P15-020 with the work up to
PR #203; MCAD-P17-029 to P17-032 add extrude joins,
cuts, reversed and two-sided extrusions, and P17-033, P17-034 and P17-038 to P17-042 tangent lines, rounded sketch corners, line pairs, angles, midpoints, symmetry and points on a line. Tag a `main` commit that includes all of it: earlier commits still
contain the wrong shapes the notes list. It is not published
until its tag passes every native gate and the official assets are verified
after download.
