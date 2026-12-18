# Part library manifests and library tables

Design: [ADR-113](../adr/ADR-113-part-libraries-and-library-tables.md).
Status: types, schemas and validation (MCAD-P18-002). Nothing resolves
libraries yet. Pins (P18-003), regeneration (P18-004), overrides (P18-005),
DesignPatch (P18-006), BOM (P18-007) and the `lib` CLI and MCP tools (P18-008)
follow.

All types live in `opencad_assembly::library` and are re-exported from
`opencad_assembly`. They are pure data: no filesystem access, no network.

## `library.ocad-lib.json` — `LibraryManifest`

Schema: [`schemas/ocad.library.schema.json`](../../schemas/ocad.library.schema.json)

```json
{
  "schema": "musubicad.library/1",
  "name": "fasteners",
  "description": "ISO metric fasteners",
  "entries": [
    {
      "entry": "iso4762_screw",
      "path": "iso4762_screw.ocad.d",
      "document": "doc:iso4762_screw",
      "description": "Socket head cap screw",
      "tags": ["iso4762", "screw"],
      "exposed_parameters": [
        { "name": "length", "unit": "length", "min": "4 mm", "max": "60 mm" },
        { "name": "nominal_d", "unit": "length", "allowed": ["3 mm", "4 mm", "5 mm"] }
      ]
    }
  ]
}
```

| Rule | Detail |
|---|---|
| Names | Library, entry, parameter and nickname names all match `[a-z0-9_]+`, at most 64 characters |
| Uniqueness | Entry names and entry paths are unique within a manifest; exposed parameter names are unique within an entry |
| Paths | ADR-003 lexical rules: relative, no `..`, root or drive components (`Component::validate_source_path`) |
| Exposed parameter | `unit` is `length` or `angle`, plus either `allowed` (no duplicates within tolerance) or both `min` and `max` (`min < max`), never both forms |
| Values | Explicit unit-bearing literals only: length `mm`, `cm`, `m`, `in`; angle `deg`, `rad`. Bare numbers, expressions and parameter references are refused |
| Limits | 4096 entries, 64 exposed parameters per entry, 256 allowed values per parameter |
| Unknown fields | Refused |

`ExposedParameter::admits("12 mm")` returns the value in SI units if it is
admitted. Comparisons use a relative tolerance of 1e-9 with a 1e-12 SI floor,
never exact float equality. Range bounds are inclusive.

## `musubicad-lib-table.json` — `LibraryTable`

Schema: [`schemas/ocad.lib-table.schema.json`](../../schemas/ocad.lib-table.schema.json)

```json
{
  "schema": "musubicad.lib-table/1",
  "libraries": [
    { "nickname": "fasteners", "path": "libs/fasteners", "revision": "sha256:<64 hex>" }
  ]
}
```

Nicknames and paths are unique; a trailing `/` does not make a path distinct.
`revision` is required and must be `sha256:` followed by 64 lowercase hex
digits (`LibraryRevision`). How the hash is computed is defined by P18-003.

## Canonical serialization

`from_json` parses and validates. `to_canonical_json` validates and then
writes a canonical form:

- entries are sorted by name and libraries by nickname;
- exposed parameters are sorted by name, and tags are sorted and deduplicated;
- two-space indent, with a trailing newline.

Equal values always produce identical bytes, which pins will rely on.

## `LibraryRef`

`LibraryRef::parse("fasteners:iso4762_screw")` parses the `nickname:entry`
form used by components, the CLI and agents. Formatting it with `Display`
gives the same text back.
