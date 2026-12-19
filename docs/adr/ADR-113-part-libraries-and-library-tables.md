# ADR-113: Part libraries and library tables

Status: Accepted (implemented by MCAD-P18-002 to P18-008)
Date: 2026-12-17
Roadmap: MCAD-P18-001 (this ADR); implementation tasks MCAD-P18-002 to P18-008

## Context

Reusable parts are central to KiCad. A project lists the libraries it uses in a
library table. Each table entry maps a short nickname to a directory of parts,
and a design names a part as `nickname:part`. The same library can then serve
many designs, its files stay plain text and reviewable, and the project table
records exactly which libraries the project depends on.

MusubiCAD has the other pieces this needs (deterministic text documents, a
semantic merge driver, policy checks, BOM and fabrication outputs). It has no
way to share parts. ADR-003 deliberately confines `Component.source_path` to
the assembly directory: relative paths only, no parent traversal, and the
canonical path must be contained in the root. Today every assembly therefore
copies its screws, bearings and motors, and agents remodel standard parts
instead of choosing them.

MusubiCAD parts are parametric, which KiCad footprints mostly are not. One
library entry such as an ISO 4762 socket-head screw could serve every length
and size, if an assembly instance could set the entry's exposed parameters
without editing the library source. ADR-059 already established that pattern
for joint coordinates: the parent graph owns per-instance values, and the
child source never changes.

## Decision

Add **project-scoped, pinned, parametric part libraries**. The design follows
KiCad's library table and keeps ADR-003's containment and identity rules.

### 1. Library directory and manifest

A library is a directory of ordinary `.ocad.d` part or assembly documents plus
one manifest, `library.ocad-lib.json`:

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
      "tags": ["screw", "iso4762"],
      "exposed_parameters": [
        { "name": "nominal_d", "unit": "length", "allowed": ["3 mm", "4 mm", "5 mm"] },
        { "name": "length", "unit": "length", "min": "4 mm", "max": "60 mm" }
      ]
    }
  ]
}
```

- Entry names match `[a-z0-9_]+` and are unique within the library. Entries
  are serialized sorted by name.
- Entry paths follow the ADR-003 rules (relative, no parent traversal,
  canonically contained), with the library directory as the root. The loaded
  document's `DocumentId` must equal `document`. Drawings are refused.
- `exposed_parameters` is the library's public interface. Only these
  parameters can be overridden by an instance (section 4). Each one has an
  explicit unit kind and either an `allowed` list or a `min`/`max` range,
  written as unit-bearing expressions. The named parameter must exist in the
  entry document and evaluate to the declared unit kind.

### 2. Project library table

`musubicad-lib-table.json` sits at an explicit project root:

```json
{
  "schema": "musubicad.lib-table/1",
  "libraries": [
    { "nickname": "fasteners", "path": "libs/fasteners", "revision": "sha256:…" }
  ]
}
```

- Nicknames match `[a-z0-9_]+`, are unique, and are serialized sorted.
- `path` is relative to the project root and must stay inside it under the
  ADR-003 rules. Shared libraries are vendored into the project (for example
  as a git submodule or a copied directory) rather than referenced in place.
- `revision` pins the library. It is the SHA-256 of the canonical manifest
  bytes followed by every entry document's existing `checksums.json`, in
  entry order. The exact byte format (`musubicad.library-pin/1`, implemented
  in P18-003) is specified in `docs/api/libraries.md`. If the library on disk does not match the pin, resolution
  refuses with a diagnostic that names the nickname and both revisions. It
  never falls back to the unpinned contents.
- **No global or per-user table in this design.** KiCad's global table is
  convenient, but it is hidden, machine-specific input that would make the
  same `.ocad` regenerate differently on different machines. A future global
  table would need its own ADR and an explicit CLI flag.
- **The project root is always passed in explicitly** by the CLI, Agent API,
  MCP and desktop layers. It defaults to the assembly document's own root.
  Core, graph and assembly modules never search parent directories for a
  table and never fetch anything over the network. Every read goes through
  the existing explicit loader callbacks (`load_child`) or a new explicit
  library-loader trait.

### 3. Library component references

A component can name a library entry instead of a path:

```json
{
  "id": "comp:screw",
  "source_kind": "library_part",
  "library": { "nickname": "fasteners", "entry": "iso4762_screw" },
  "source_doc": "doc:iso4762_screw"
}
```

- The new `ComponentSourceKind::LibraryPart` (and `LibraryAssembly`) makes
  readers that predate this ADR refuse the document, matching how
  `ArticulatedAssembly` and `FlexibleAssembly` were introduced. `source_path`
  is empty for library components.
- Resolution goes nickname → table entry (pin checked) → manifest entry →
  contained document path → existing child regeneration. Identity, cycle,
  budget and per-instance failure reporting are unchanged, so a failed
  library child cannot corrupt the parent document.
- The resolved revision is captured in the regeneration report and in review
  snapshots, as ADR-059 does for versioned child sources. A library change
  between review and commit refuses the commit.

### 4. Per-instance parameter overrides

An instance of a library component can carry
`parameter_overrides: { "<exposed name>": "<unit-bearing expr>" }`.

- Only exposed parameters can be overridden. Overrides must be explicit
  unit-bearing literals within the declared `allowed` set or range. Unknown
  names, wrong units, out-of-range values, non-finite values and references to
  parent parameters are refused. Parent-parameter-driven overrides are a
  possible extension with their own dependency rules, not part of this design.
- Evaluation applies the overrides to a copy of the child document through the
  existing `set_parameter` validation and regeneration path. Library source
  bytes never change. A failure is reported for that instance and names the
  override.
- The regeneration cache key includes the library revision and the canonical,
  sorted override set. Two instances that share a component but have different
  overrides never share a body.

### 5. DesignPatch, review and history

All edits are typed DesignPatch operations with dry-run, validation, review
and opaque history:

- `add_component` with a `library` source (the existing operation, extended)
- `set_instance_parameter_override` / `remove_instance_parameter_override`

The semantic diff and merge driver treat overrides as first-class fields.

Re-pinning is not a DesignPatch operation (amended in MCAD-P18-006): the pin
lives in the project's `musubicad-lib-table.json`, outside the `.ocad`
document that DesignPatch edits. A `musubicad lib pin` command (MCAD-P18-008)
changes it after review. The table is a plain, canonical JSON file, so Git
shows a pin change as a one-line diff, and two branches that pin the same
nickname to different revisions conflict on that line instead of picking one
silently.

### 6. Outputs

- **BOM** (ADR-047) groups lines by `(nickname, entry, revision, sorted
  overrides)`. For example, `fasteners:iso4762_screw nominal_d=3 mm length=10 mm`
  and `… length=12 mm` are separate lines. Each line carries the library
  description for readable output.
- STEP, 3MF, GLB, URDF and drawings consume the regenerated instance bodies as
  they do today. No exporter needs library-specific logic.

### 7. Agent and CLI surface

This is where libraries pay off for an AI-native tool: agents choose verified
parts instead of remodelling them.

- `musubicad lib list [--project-root DIR]`, `lib show nickname:entry`, and
  `lib search <text>` (over names, tags and descriptions) are read-only.
- `lib verify` regenerates every entry at its default parameters, plus the
  boundary values of each exposed range, and checks each pin.
- Matching Agent API and MCP tools carry the same arguments. The same
  operations are later exposed in the desktop UI through backend commands, so
  every UI command also exists in the CLI and Agent API.

## Out of scope

- Fetching libraries from a network or registry, and global or per-user tables
- Electrical data (symbols, nets, footprints) and importing KiCad files
- Expression overrides that depend on parent parameters (a future extension)
- Editing library entries from inside a consuming assembly

## Implementation plan

| Task | Scope | Evidence |
|---|---|---|
| MCAD-P18-002 | Manifest and table types, schemas, deterministic serialization, validation | Round-trip and refusal tests (bad names, duplicates, escapes, unit kinds) |
| MCAD-P18-003 | Pin computation and explicit library-loader trait | Golden revision; tamper and refusal tests |
| MCAD-P18-004 | `LibraryPart` components resolved through regeneration | Mock and OCCT regeneration; old-reader refusal; cycle and identity tests |
| MCAD-P18-005 | Per-instance overrides and cache keys | Independent volume/bounds per override; out-of-range refusal; shared-component isolation |
| MCAD-P18-006 | Override DesignPatch operations, diff, merge conflicts | Dry-run/apply/history tests; per-parameter merge conflict test |
| MCAD-P18-007 | BOM grouping by revision and overrides | Deterministic CSV/JSON goldens |
| MCAD-P18-008 | `lib` CLI (including `pin`), Agent API and MCP tools; fastener example | CLI tests; example assembly using two screw lengths |

The fastener library lives at `examples/fastened_plate.ocad.d/libs/fasteners`, not
`examples/libs/fasteners`. A library path must stay inside the project root,
which is the consuming assembly's own root (§2), so a library shared by
several example assemblies would need a project root above them.

Each task updates `schemas/`, migrations and round-trip tests wherever it
touches `.ocad` data, as AGENTS.md requires.

## Consequences

### Positive

- Standard parts are modeled once, verified once, and reused across assemblies.
- Library pins make reuse reproducible and reviewable in the same way as the
  rest of the Design Graph.
- Agents get a searchable catalog of verified parametric parts.

### Negative

- One more resolution layer (nickname → table → manifest → document) with its
  own diagnostics.
- Vendoring libraries into each project duplicates bytes on disk. This is
  intentional, in exchange for deterministic regeneration.

## Alternatives considered

| Alternative | Rejected because |
|---|---|
| Allow `../` in `source_path` | Breaks ADR-003 containment; no pinning or catalog |
| Global per-user library table (KiCad style) | Hidden machine-specific input; non-deterministic regeneration |
| Copy library parts into each assembly | No single source of truth; updates cannot be reviewed as one change |
| Non-parametric entries (one document per size) | Combinatorial file growth; loses MusubiCAD's parametric advantage |
