# ADR-114: Desktop part library panel

Status: Accepted (implementation in progress: MCAD-P19-002 and P19-003 landed; P19-004 and P19-005 to follow)
Date: 2026-12-19
Roadmap: MCAD-P19-001 (this ADR); implementation tasks MCAD-P19-002 to P19-005

## Context

ADR-113 (Phase 18) added pinned, project-scoped part libraries. An assembly
can place `library_part` components, override exposed parameters per
instance, and list each configuration on its own BOM line. All of this works
from the CLI, the Agent API and MCP:

- `musubicad lib list | show | search | verify | pin`;
- DesignPatch `add_component` / `add_instance` with a `library_part`
  component, plus `set_instance_parameter_override` and
  `remove_instance_parameter_override`.

The desktop app already regenerates and previews library parts: its preview
loads the project library table (MCAD-P18-006). It offers no way to browse a
library, insert a library part or edit an override, though. ADR-113 §7
deferred these controls to "backend commands later".

ADR-058 governs desktop editing. The frontend owns view state and form
drafts. The backend owns the source, admission, DesignPatch planning,
verification, history and persistence. Every UI model command also exists as
a CLI or Agent API route, and `modules/desktop/tests/command_parity.rs`
enforces that. Each new control here follows the existing
`inspect_* / plan_* / apply_*` pattern of ADR-102 and ADR-111.

## Decision

### 1. One shared library query implementation

`list`, `show` and `search` live in `modules/cli/src/library_cmd.rs` today.
`verify` and `pin` live there too. They move to `opencad_desktop::libraries`, so
that the CLI, Agent API, MCP and Tauri call the same functions.
`opencad-cli` already depends on `opencad-desktop`. The move changes no CLI,
Agent or MCP output: the existing `library_cli` tests guard it.

### 2. Read-only catalogue: `inspect_libraries`

`inspect_libraries { path }` takes the open assembly document and uses its own
root as the project root, the same rule as regeneration (ADR-113 §2). It
returns:

- the document revision, so a later plan can detect a stale view;
- every table library with its pin status, from `lib list`;
- every entry of every readable library, with description, tags and exposed
  parameters (unit, allowed values or range), from `lib show`;
- the document's library components and their instances, each with its
  current overrides.

A document without a library table returns an empty catalogue with a reason,
not an error. A part or drawing document is refused. Search is a view filter
over this catalogue in the frontend: it does not change what the backend
admits.

Routes: Tauri `inspect_libraries_cmd`, Agent `opencad.inspect_libraries` and
MCP `inspect_libraries`.

### 3. Insert a library part: `plan_library_insert` / `apply_library_insert`

The insert intent contains:

- the document revision and `reference` (`nickname:entry`);
- the instance `name`;
- a translation as three explicit-unit length literals (for example `"25 mm"`);
- a rotation as three explicit-unit angle literals (for example `"180 deg"`)
  about the global X, Y and Z axes, applied in that order (extrinsic X-Y-Z);
  all three default to `0 deg`;
- optional `parameter_overrides`.

The backend:

1. checks the revision and resolves the entry through the pinned table (pin,
   files and document identity, as for regeneration);
2. checks every override against the entry's exposed parameters, so a
   non-literal, unexposed or out-of-range value is refused at plan time;
3. converts the translation to metres and the angles to radians, and builds
   the rotation matrix `Rz · Ry · Rx`. The matrix is orthonormal with
   determinant +1 within the existing placement tolerance. The stored
   placement keeps the existing `translation_m` and `rotation` form, so the
   schema does not change;
4. reuses the document's component for that reference if one exists, otherwise
   adds one with a globally free `component:` ID;
5. assigns a globally free `instance:` ID;
6. builds one DesignPatch of `add_component` (when needed) and `add_instance`,
   and verifies it through the existing verified dry run, which refuses any
   patch that makes an instance fail to regenerate (MCAD-P18-006).

The plan returns the patch, the new instance's regenerated volume and bounds,
and the BOM line the instance joins: an existing line or a new one. Apply
re-plans from the current source and checks the revision. It then applies
through the shared desktop patch transaction with history, as hole and sketch
creation do. A refused plan or apply writes nothing.

Mates and patterns stay in the existing assembly tools. For example, the
`fastened_plate` screws are inserted with `X = 180 deg`, so that each head
rests on the plate and the shank points down through its hole.

Routes: Tauri `plan_library_insert_cmd` / `apply_library_insert_cmd`, Agent
`opencad.plan_library_insert` / `opencad.apply_library_insert`, and the
matching MCP tools.

### 4. Edit an override: `plan_library_override` / `apply_library_override`

The intent is `{ revision, instance, name, value }`. A literal `value` sets the
override; `null` removes it and returns the parameter to the library default.
The backend:

- refuses an instance that is not a library part, a parameter the entry does
  not expose, and a value it does not admit;
- plans `set_instance_parameter_override` or
  `remove_instance_parameter_override`;
- verifies the patch as in §3.

The plan returns the instance's volume and bounds before and after, and the
BOM line it moves to. Apply works as in §3. An edit that sets the same value is
a no-op under the existing no-op semantics.

Routes: Tauri `plan_library_override_cmd` / `apply_library_override_cmd`,
Agent `opencad.plan_library_override` / `opencad.apply_library_override`, and
the matching MCP tools.

### 5. The Libraries panel

`apps/desktop/ui` gains a Libraries panel, shown for assembly documents:

- **Libraries:** each table library with its pin status. A stale pin shows the
  `musubicad lib pin <nickname>` command to run after review. The panel does
  not re-pin, because a pin is a reviewed project decision outside the
  document (ADR-113 §5).
- **Catalogue:** the entries, a search box that filters them by reference,
  description and tags, and the selected entry's exposed parameters.
- **Insert form:**
  - the instance name;
  - position X, Y and Z with a length unit selector;
  - rotation about X, Y and Z with an angle unit selector (`deg` or `rad`);
  - one control per exposed parameter: a select list for allowed values, or a
    text field showing its range for range parameters;
  - Review, which calls `plan_library_insert`, then Apply.
- **Overrides:** for a selected library instance, each exposed parameter with
  its current value (default or override). It is edited with the same controls
  and goes through Review, then Apply via `plan_library_override`.

As in ADR-111, any change to the form, the document or the selection
invalidates a review. Late IPC results are discarded by sequence, path and
revision checks. The frontend never edits source JSON or computes geometry.

## Out of scope

- Re-pinning, adding a library to a table, or editing library entries from the
  desktop app
- Mates and patterns for inserted parts (existing tools handle them)
- Network registries, and global or per-user tables (as in ADR-113)

## Consequences

### Positive

- Desktop users can find, insert and reconfigure verified library parts with
  the same checks as agents and the CLI.
- One shared library query implementation serves every surface.

### Negative

- Three command families and a new panel, each with parity and smoke tests.
- The library module moves between crates, but its tests and output stay the
  same.

## Implementation plan

| Task | Scope | Evidence |
|---|---|---|
| MCAD-P19-002 | Shared `opencad_desktop::libraries`; `inspect_libraries` (Tauri, Agent, MCP) | Unchanged `lib` CLI tests; catalogue tests on both library examples; refusal of parts and missing tables |
| MCAD-P19-003 | `plan/apply_library_insert` (backend, Agent, MCP, Tauri handler) | OCCT volume and bounds of the inserted instance, including a 180° and a 90° rotation; component reuse; free IDs; refusals (stale revision, unexposed or out-of-range override, tampered library); history undo |
| MCAD-P19-004 | `plan/apply_library_override` (backend, Agent, MCP, Tauri handler) | Before/after volumes; BOM line move; set, replace and remove; refusals; no-op; history |
| MCAD-P19-005 | Libraries panel in `apps/desktop/ui` | Command parity audit; desktop smoke on `fastened_plate`; review invalidation; docs and screenshots |
