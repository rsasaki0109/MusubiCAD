# Part library manifests and library tables

Design: [ADR-113](../adr/ADR-113-part-libraries-and-library-tables.md).
Status: types, schemas and validation (MCAD-P18-002); pins and the explicit
loader (MCAD-P18-003). Components do not resolve libraries yet. Regeneration
(P18-004), overrides (P18-005), DesignPatch (P18-006), BOM (P18-007) and the
`lib` CLI and MCP tools (P18-008) follow.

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
digits (`LibraryRevision`). How it is computed is described in the next section.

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

## Pins and the library loader (`opencad_assembly::library_pin`)

### Reading libraries

All reads go through the `LibrarySource` trait:

```rust
pub trait LibrarySource {
    fn read_manifest(&self, library_path: &str) -> Result<String>;
    fn read_entry_checksums(&self, library_path: &str, entry_path: &str) -> Result<String>;
    fn list_entry_files(&self, library_path: &str, entry_path: &str) -> Result<Vec<String>>;
}
```

`FsLibrarySource::new(project_root)` is the filesystem implementation. The
caller always passes the project root explicitly; nothing searches parent
directories and nothing goes over the network. Every read goes through two
checks:

1. ADR-003 lexical checks on the path. Library paths must also use `/` as
   the separator; `\` is refused so pins and resolution are the same on
   every platform.
2. Canonicalization, after which the path must stay inside the project root
   (for a library directory) or inside its library (for a manifest or entry).
   Symbolic-link escapes are refused.

Entries must be expanded `.ocad.d` directories. Packed `.ocad` entries are
refused for now. `list_entry_files` walks an entry without following links. It
refuses symbolic links, special files, non-UTF-8 names and nested `.ocad.d`
documents inside an entry.

### Computing and checking a pin

- `compute_library_revision(source, library_path)` returns the validated
  manifest and its revision.
- `resolve_pinned_library(source, table, nickname)` returns a `PinnedLibrary`
  only if the computed revision equals the table pin. Otherwise it refuses
  with an error naming the nickname, the path, and both revisions.

### Pin format (`musubicad.library-pin/1`)

The revision is `sha256:` plus the lowercase hex SHA-256 of this text:

```text
musubicad.library-pin/1
manifest <byte length of the canonical manifest JSON>
<canonical manifest JSON, ending in a newline>
entry <entry> <path>                 # entries sorted by name
<file> <sha256>                      # that entry's checksums.json, sorted by file
...
```

Each entry's `checksums.json` must use `"algorithm": "sha256"`, list at least
one file, and give 64-hex hashes. Its file keys pass the same path checks
(no `\`, no `..`, no absolute paths) and may not name `checksums.json`
itself. The keys must equal the set of files in the entry directory exactly:
an unlisted file or a listed file that does not exist is refused. It is parsed and re-emitted in the line form
above, so JSON whitespace and CRLF line endings do not change the pin. A
changed checksum, entry, path or manifest field does.

### What a pin guarantees

The pin covers checksum manifests, not document bytes. Because every file in
an entry must be listed in its `checksums.json`, no file can be added to an
entry without changing the pin. A document file edited
without updating its `checksums.json` is refused later, when P18-004 loads the
entry and the existing `.ocad` reader verifies the files against their
checksums. An edited `checksums.json` changes the pin and is refused at
resolution.
