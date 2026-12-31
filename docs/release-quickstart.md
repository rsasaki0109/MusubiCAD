# MusubiCAD CLI quick start

This archive contains the `musubicad` CLI executable and a real, reviewable bracket example.
MusubiCAD is early-stage software; archive signing and notarization are not yet available.

The CLI was called `opencad` before v0.2.0. The archive keeps that name working: `opencad` is a
symbolic link on Linux, and `opencad.cmd` forwards to `musubicad.exe` on Windows.

## Verify the executable

Linux:

```bash
./musubicad version
```

Windows PowerShell:

```powershell
./musubicad.exe version
```

The output must report the same version as the archive name. Only use archives downloaded from the
official [MusubiCAD releases](https://github.com/rsasaki0109/MusubiCAD/releases) page.

## Verify the download

Download the archive and `SHA256SUMS` from the same release into one folder, and check the
archive before you extract it. `SHA256SUMS` has one line per archive: its SHA-256 as 64
hexadecimal digits, two spaces, and the file name.

Linux:

```bash
sha256sum --check --ignore-missing SHA256SUMS
```

It must print `musubicad-cli-v0.4.0-linux-x86_64.tar.gz: OK`, with the version you
downloaded. `--ignore-missing` skips the archives you did not download.

Windows PowerShell; put the name of your archive in the first line:

```powershell
$archive = "musubicad-cli-v0.4.0-windows-x86_64.zip"
$line = Get-Content SHA256SUMS | Where-Object { $_.EndsWith("  $archive") }
$expected = ($line -split "  ")[0]
$actual = (Get-FileHash -Algorithm SHA256 -LiteralPath $archive).Hash
if ($line -and $actual -eq $expected) { "SHA-256 OK: $archive" } else { throw "SHA-256 mismatch: $archive" }
```

Do not run the archive if the check fails. A matching SHA-256 shows that the file is the one
listed in `SHA256SUMS`. It does not show who made it: the archives are not code-signed.

## Regenerate the included model

```bash
./musubicad regen examples/bracket.ocad.d
```

On Windows, replace `./musubicad` with `./musubicad.exe`. Successful regeneration reports the OCCT
kernel, regenerated features, volume in cubic metres, and mass in kilograms.

## Generate a complete design review

```bash
./musubicad review \
  examples/bracket.ocad.d \
  examples/agent/review_width_patch.json \
  --output review
```

Open `review/review.html` to inspect the `80 mm → 100 mm` change. The source document is not
mutated. Rendering requires a working Vulkan driver on Linux or
DirectX 12/Vulkan on Windows.

## Platform security notices

The archives are not yet code-signed. Windows SmartScreen may therefore ask for
confirmation. Inspect the checksum and repository source before choosing to run an unsigned build.

Reproducible editing tutorial: `docs/tutorials/editing.md` (distributed as
`EDITING-TUTORIAL.md` in CLI archives). Run `python tools/run_editing_tutorial.py`
in a built checkout, or pass the packaged `--binary` and `--fixture` paths.
The real MCP/Agent exercise checks reviews, stale/unit refusals, source identity,
Undo/Redo and native analytic dimensions/volume; it is not actual client-host
integration evidence. The inputs are in `examples/agent/editing_tutorial.json`.


CLI archives since v0.3.1 also contain `ASSEMBLY-TUTORIAL.md` and
`tools/run_assembly_tutorial.py`. Run the latter with `--binary ./musubicad`
(or `.\musubicad.exe` on Windows) to exercise both parent-context mechanisms
through actual MCP/Agent and independently check the exported geometry.
Published v0.2.0 predates these APIs and does not contain those tutorial inputs.
