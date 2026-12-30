# MusubiCAD CLI v0.4.0 release evidence

Task: MCAD-P15-022. Observed on 2026-12-30 UTC.

The [official v0.4.0 release](https://github.com/rsasaki0109/MusubiCAD/releases/tag/v0.4.0) was
published at **2026-12-30T06:40:52Z**, neither draft nor prerelease. The tag
workflow built and published every archive; no local binaries were uploaded.

## Source and gates

- Tagged main commit: `1cc14b49d588beeaf087d0f9a8c25698877930ee` (PR #253 merge).
- Annotated tag object: `9f2f6d3259c2ed3c3e157d57016b316c4140c3b0`.
- `python tools/test_release_version.py --tag v0.4.0` passed.
- [Main CI 52665095596](https://github.com/rsasaki0109/MusubiCAD/actions/runs/52665095596),
  [main Desktop 52665095572](https://github.com/rsasaki0109/MusubiCAD/actions/runs/52665095572) and
  [main Pages 52665095549](https://github.com/rsasaki0109/MusubiCAD/actions/runs/52665095549) passed.
- [Tag Release 52667272617](https://github.com/rsasaki0109/MusubiCAD/actions/runs/52667272617) passed:
  plan, Linux, Windows and publication. Each native archive was extracted and ran
  the editing and assembly tutorials before upload.
- [Tag Desktop 52667271920](https://github.com/rsasaki0109/MusubiCAD/actions/runs/52667271920):
  the Linux and Windows builds passed. Its packaged Linux smoke test was still
  queued when this was written; the same commit passed that test on `main`.

## Official assets

| Asset | Bytes | SHA-256 |
|---|---:|---|
| `SHA256SUMS` | 213 | `4eaf204f470abe93065e0f383654d91d016702d662f9ac0df4dce34f85a0b092` |
| `musubicad-cli-v0.4.0-linux-x86_64.tar.gz` | 27265622 | `5f9a28c746b2d501205fb157e5e1538a3fa4606f8d90b067f4f80ca834072a94` |
| `musubicad-cli-v0.4.0-windows-x86_64.zip` | 22492371 | `82236d1df692f081e4cc59159266ddcee05ad4e13d4e432ae18b9727fff73ca6` |

There are no macOS archives ([ADR-155](../adr/ADR-155-drop-macos.md)).

## Independent check of the downloads

Both archives were downloaded from the release page and matched `SHA256SUMS`
before extraction. With the downloaded Linux binary:

- `musubicad version` reports `musubicad 0.4.0` and `OCCT 8.0.0 (cadrum static)`.
- `musubicad regen` rebuilds the included bracket.
- The included editing and assembly tutorials pass.
- `install.sh` installs v0.4.0 as the latest release.

The Windows archive holds `musubicad.exe` for x86-64, the guides and the licence. It was not
run after download; its run is the native Windows step of the tag workflow.

## Scope

CLI archives are unsigned. A checksum verifies the bytes, not the publisher.
Desktop installers are not part of this release. The tutorials use real MCP and
Agent calls with no model turns, so they are not evidence of a particular client.
This publication adds no maturity credit.
