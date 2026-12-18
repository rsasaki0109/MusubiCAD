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
without updating its `checksums.json` is refused when the entry is resolved
for regeneration: the resolver hashes every entry file against its checksum
before anything is loaded (see below). An edited `checksums.json` changes the
pin and is refused at resolution.

## Library components in regeneration (`opencad_assembly::library_resolve`)

A component names a library entry instead of a path:

```json
{
  "id": "component:bracket",
  "source_path": "",
  "source_doc": "doc:bracket_001",
  "source_kind": "library_part",
  "library": { "nickname": "basic", "entry": "bracket" }
}
```

- `Component::library_part(id, LibraryRef, source_doc)` builds one.
  `Component::validate` requires `library` and an empty `source_path` for
  `library_part`, and refuses `library` on every other kind. Path components
  serialize exactly as before.
- Readers that predate ADR-113 have no `library_part` variant, so they refuse
  the document instead of loading it without its library.
- `LibraryResolver::new(project_root, table)` or
  `LibraryResolver::load(project_root)` (reads
  `<project_root>/musubicad-lib-table.json`) holds the explicit project root.
  Nothing searches parent directories.
- `regenerate_assembly_with_libraries(..., Some(&resolver))` resolves each
  library component by nickname → pinned table entry → manifest entry →
  contained entry directory. It then checks:
  1. the manifest entry's `document` equals the component's `source_doc`;
  2. every entry file matches `checksums.json`, before anything is loaded;
  3. the loaded document id equals `source_doc` and the document is a part.
  Only then is the path handed to the caller's `load_child`.
- Library entries must be part documents, so a library component can never
  recurse into an assembly and form a cycle. Two components that resolve to
  the same entry, or a library and a path component that name the same
  directory, are refused like duplicate path components.
- Every failure (no table, stale pin, unknown entry, identity mismatch,
  tampered file) is reported for that instance as `InstanceRegenStatus::Failed`
  and never mutates the model. `regenerate_assembly` (no table) reports
  library components as failed.
- Each leaf of a library component records `ScopedLeaf.library`: the
  `nickname:entry` and pinned `LibraryRevision` it was built from.
- A resolver is a snapshot for one regeneration: each library is pinned and
  verified once, so all instances see the same revision.

## Per-instance parameter overrides

An instance of a library component can set the entry's exposed parameters:

```json
{
  "id": "instance:right",
  "component": "component:bracket",
  "placement": { "...": "..." },
  "fixed": false,
  "name": "Right Bracket",
  "parameter_overrides": { "thickness": "12 mm" }
}
```

- `Instance.parameter_overrides` is a name → value map, serialized sorted by
  name and only when non-empty. Only instances of `library_part` components
  may carry it (`AssemblyModel::validate`).
- Structural rules (`validate_parameter_overrides`), checked with the
  document: at most 64 overrides, names match `[a-z0-9_]{1,64}`, and each
  value is an explicit, finite length or angle literal (`mm`, `cm`, `m`,
  `in`, `deg`, `rad`). Bare numbers, expressions and references to parent
  parameters are refused, so a malformed override makes the document invalid.
- Library rules (`ResolvedLibraryEntry::apply_parameter_overrides`), checked
  at regeneration: the name must be one of the entry's
  `exposed_parameters` and a parameter of the entry document, and the value
  must have the exposed unit kind and lie in its `allowed` set or `min`/`max`
  range (with a 1e-9 relative tolerance). A failure is reported for that
  instance only and names the override; other instances still regenerate.
- Overrides are applied to the loaded copy of the entry's parameters, then
  the part regenerates through the normal path. Library files never change.
- Each instance regenerates its own body, so instances with different
  overrides never share geometry. `ScopedLeaf.library` records
  `(nickname:entry, revision, parameter_overrides)`, which identifies the
  geometry for any cache or BOM grouping built on top (P18-007).

## Library DesignPatch operations

Library components and overrides are edited only through DesignPatch:

- `add_component` with a `library_part` component (and `add_instance` with
  `parameter_overrides`) use the existing operations;
  `Component::validate` and `validate_instance_parameter_overrides` run on
  the result.
- `set_instance_parameter_override { instance_id, name, value }` sets or
  replaces one override; `remove_instance_parameter_override { instance_id,
  name }` removes one, and refuses a name that is not overridden.
- Dry run reports each change as `assembly_instance_changed` with field
  `parameter_overrides.<name>`. With verification, an override the library
  does not admit gives `passed: false` and names the exposed range or set.
  Apply refuses such a patch without writing, because verified apply rejects
  any patch that makes an assembly instance fail to regenerate.
- Three-way merge treats each override as its own field. Different
  parameters of one instance merge; the same parameter with different values
  conflicts as `<instance>/parameter_overrides/<name>`; removing an instance
  that the other side re-parameterized is a `remove_modify` conflict. Rebase
  targets one override at a time, and a placement edit is not made stale by a
  concurrent override change.
- History records override edits like any other verified patch.

Re-pinning a library is not a DesignPatch operation. The pin lives in the
project's `musubicad-lib-table.json`, outside the `.ocad` document that
DesignPatch edits; it will be changed by the `musubicad lib` commands
(MCAD-P18-008).

The `musubicad regen` and export commands load the table from the assembly
document's own root when `musubicad-lib-table.json` is there, and so does
`musubicad bom` (see below). URDF, parent-context constraints, articulation
and articulated source snapshots refuse library components with a clear error
until their own tasks support them.

## Library parts in the BOM

`musubicad bom`, `opencad.bom_document` and the `bom_document` MCP tool
(ADR-047) resolve library components through the root assembly's
`musubicad-lib-table.json`. That one pinned snapshot is used for every
assembly level, and every entry's files are verified before counting. A
library part without a table, a tampered entry or a mismatched pin refuses
the whole BOM and writes nothing.

Library leaves form one line per `(nickname, entry, revision, sorted
overrides)` (ADR-113 §6). Two instances with the same overrides share a line;
the same entry with a different override, or none, is a separate line.
`leaf_part_count` therefore counts distinct library configurations. A library
row carries a `library` object (`opencad_assembly::BomLibraryLine`):

```json
"library": {
  "nickname": "basic",
  "entry": "bracket",
  "revision": "sha256:87ea…",
  "description": "Bracket with a mounting hole",
  "parameter_overrides": { "thickness": "12 mm" }
}
```

`parameter_overrides` is omitted when the line uses the library defaults.
Path parts have no `library` key, so their JSON is unchanged. Rows are sorted
by document, source path, then overrides. Override values are the authored
explicit-unit literals, not normalized numbers, so `12 mm` and `0.012 m`
would form separate lines.

The CSV keeps its first four columns and appends `library`
(`nickname:entry`), `library_revision`, `library_description` and
`parameter_overrides` (`name=value` pairs, sorted by name and joined by `; `).
These columns are empty quoted strings for path parts. Goldens for the
`library_brackets` example are in `modules/cli/tests/golden/library-brackets-bom.{json,csv}`.
