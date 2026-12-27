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
before anything is loaded (see below). Entry files are hashed like document
checksums (`opencad_core::document_file_sha256_hex`): a `.json` file is hashed
with LF line endings, so a Git checkout that rewrites LF to CRLF (Windows
`core.autocrlf`) still verifies, while other files are hashed byte for byte.
An edited `checksums.json` changes the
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
- Within one regeneration, instances of the same document, at the same
  revision and with the same overrides, share one regenerated part and place
  their own copy of its body (MCAD-P17-058). Instances with different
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
DesignPatch edits; `musubicad lib pin` changes it (see below).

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

## `musubicad lib`: list, show, search, verify, pin

Each operation takes an explicit project root, the directory that holds
`musubicad-lib-table.json` (`--project-root DIR`, default `.`). Nothing
searches parent directories and nothing goes over the network. Every command
prints JSON, and the Agent API and MCP tools return the same JSON.

| CLI | Agent API | MCP tool | Writes |
|---|---|---|---|
| `lib list` | `opencad.lib_list { project_root }` | `lib_list` | no |
| `lib show nickname:entry` | `opencad.lib_show { project_root, reference }` | `lib_show` | no |
| `lib search <text>` | `opencad.lib_search { project_root, query }` | `lib_search` | no |
| `lib verify [nickname]` | `opencad.lib_verify { project_root, nickname? }` | `lib_verify` | no |
| `lib pin <nickname>` | `opencad.lib_pin { project_root, nickname }` | `lib_pin` | the table only |

The Agent API refuses an argument that a method does not take.

- **list** reports each table library with its pinned `revision`, the
  `current_revision` computed from the files on disk, `pin_ok`, the manifest
  name and description, and the sorted entry names. A library that cannot be
  read is still listed, with `error`.
- **show** returns one manifest entry (document, description, tags, exposed
  parameters with units and allowed values or ranges) and its library's pin
  status.
- **search** matches the text, case-insensitively, against each
  `nickname:entry` reference, the library name and description, and each
  entry's description and tags. Hits are sorted by reference. A library that
  cannot be read fails the search; `lib list` shows why.
- **verify** checks each pin, hashes every entry file against its
  `checksums.json`, then regenerates every entry once at its defaults and once
  for each allowed value or range bound of each exposed parameter, one
  parameter at a time, in name order. A case passes when regeneration succeeds
  and the solid's volume is at least 1 mm³ (`1e-9 m^3`). The report has
  `passed` and, for each case, `parameter_overrides`, `volume_m3` or `error`.
  The CLI exits non-zero when `passed` is false; the Agent API returns the
  report either way. A stale pin is reported with the command that re-pins
  it.
- **pin** recomputes the revision of one library from its files. Before
  writing, it resolves every entry against the new revision, so a pin is
  refused if any entry file does not match its checksums. The table is
  rewritten in canonical form by atomic replacement, and only when the
  revision changed (`changed: false` otherwise). A re-pin is a one-line Git
  diff in `musubicad-lib-table.json`.

Re-pin only after reviewing the library change. `lib verify` before and
after `lib pin` is the intended workflow:

```bash
musubicad lib verify --project-root my_robot.ocad.d   # reports the stale pin
musubicad lib pin basic --project-root my_robot.ocad.d
musubicad lib verify --project-root my_robot.ocad.d   # passed: true
```

The `fastened_plate` example (`examples/fastened_plate.ocad.d`) holds a
`fasteners` library with one parametric screw. It shows the whole workflow:
search, show, verify, an assembly with two screw lengths, and a BOM with one
line per length. See `examples/README.md`.

These operations live in `opencad_desktop::libraries` (ADR-114) and are shared
by the CLI, the Agent API, MCP and the desktop app.

## Library panel state: `inspect_libraries`

`opencad_desktop::libraries::inspect_libraries(path)` reads the panel state
for the assembly at `path` (MCAD-P19-002): Tauri `inspect_libraries_cmd`,
Agent `opencad.inspect_libraries { path }`, MCP `inspect_libraries`. The
project root is the assembly's own root (the `.ocad.d` directory or the
parent of an `.ocad` file). The result holds:

- `revision`: the assembly's design-state revision, for later plan/apply
  guards;
- `libraries`: the same summaries as `lib list`;
- `entries`: every entry of every readable library, sorted by
  `nickname:entry`, with its pin status and manifest entry (description,
  tags, exposed parameters with units and allowed values or ranges);
- `components`: the assembly's `library_part` components, sorted by id, each
  with its reference and instances (id, name, `parameter_overrides`).

A project without `musubicad-lib-table.json` returns empty lists and an
`unavailable` reason, so the panel can say why. Part and drawing documents
are refused. The call writes nothing.

## Inserting library parts: `plan_library_insert` / `apply_library_insert`

`opencad_desktop::library_insert` inserts one library entry into an assembly
(ADR-114 §3, MCAD-P19-003): Tauri `plan_library_insert_cmd` /
`apply_library_insert_cmd`, Agent `opencad.plan_library_insert` /
`opencad.apply_library_insert`, and MCP tools of the same names. The intent:

```json
{
  "revision": "<revision from inspect_libraries>",
  "reference": "fasteners:iso4762_screw",
  "name": "Screw 5",
  "translation": ["90 mm", "10 mm", "9 mm"],
  "rotation": ["180 deg", "0 deg", "0 deg"],
  "parameter_overrides": { "length": "12 mm" }
}
```

- Translation literals take `mm`, `cm`, `m` or `in`. Rotation literals take
  `deg` or `rad` and turn about the global X, Y and Z axes, applied in that
  order (extrinsic). The stored matrix is `Rz · Ry · Rx`. Entries within
  `1e-12` of 0 or ±1 are stored exactly, so quarter and half turns stay
  canonical. `rotation` defaults to no rotation.
- The plan refuses a stale revision, an empty name, a non-assembly document,
  an unknown entry, a library whose pin or entry checksums do not match, and
  an override that is not an explicit literal, not exposed, or not admitted
  by the entry's allowed values or range.
- It reuses the assembly's component for the reference, or adds one. New
  `component:` and `instance:` IDs are `<prefix>:<entry>`, or
  `<prefix>:<entry>_N` with the smallest free N, checked against every ID in
  the assembly model.
- It regenerates the assembly before and after with OCCT. An insert that
  newly breaks any instance, or whose new instance is smaller than 1 mm³
  (`1e-9 m^3`), is refused.
- The plan returns the DesignPatch (`add_component` when needed, then
  `add_instance`), the placement, the new instance's `volume_m3` and world
  bounds, and its `bom_line`: the reference, pinned revision, overrides, and
  the quantity on that line before and after. A line counts the assembly's
  own instances and pattern occurrences with the same component and
  overrides; 0 before means a new line.
- Apply re-plans from the file and commits through DesignPatch history. It
  writes only if the assembly did not change during verification, and
  returns the plan, the new revision and the history state, so undo works as
  for every other desktop edit.

The `fastened_plate` screws are inserted this way with
`rotation: ["180 deg", "0 deg", "0 deg"]`, so the head rests on the plate and
the shank points down.

## Editing overrides: `plan_library_override` / `apply_library_override`

`opencad_desktop::library_override` edits one override of one library
instance (ADR-114 §4, MCAD-P19-004): Tauri `plan_library_override_cmd` /
`apply_library_override_cmd`, Agent `opencad.plan_library_override` /
`opencad.apply_library_override`, and MCP tools of the same names.

```json
{ "revision": "<from inspect_libraries>", "instance": "instance:screw_1",
  "name": "length", "value": "12 mm" }
```

- A literal `value` sets or replaces the override; `null` removes it, so the
  instance uses the library default. This plans
  `set_instance_parameter_override` or `remove_instance_parameter_override`.
- Refused: a stale revision, a non-assembly document, an unknown instance, an
  instance that is not a library part, a parameter the entry does not expose
  (also for removal), and a value that is not an explicit literal or is not
  admitted by the entry's allowed values or range.
- Setting the current value, or removing an override that is not set, is a
  no-op: `no_op: true`, an empty patch, equal `before` and `after`. Apply
  writes nothing and adds no history entry.
- Otherwise the assembly is regenerated with OCCT before and after. The edit
  is refused if any instance newly fails, if the edited instance fails, or if
  it is smaller than 1 mm³.
- The plan reports the instance's overrides, `volume_m3` and world bounds
  `before` and `after`, and two BOM lines with their quantities before and
  after the edit: `bom_line_before`, the line the instance leaves, and
  `bom_line_after`, the line it joins. A quantity of 0 means the line does
  not exist on that side.
- `warnings`, absent when empty: cuts that miss their body in a part of the assembly
  because of the edit (`cut_removes_nothing`, `copy_removes_nothing`). The review of an
  insert has them too.
- Apply re-plans from the file and commits through DesignPatch history. It
  writes only if the assembly did not change during verification.
