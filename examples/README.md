# Examples

Ready-to-use MusubiCAD documents and Agent API requests.

## Documents

| Directory | Template | Features |
|---|---|---|
| `robot_arm_assembly.ocad.d` | `musubicad new <path> robot-arm` | 4-part articulated arm: base turret, upper link, forearm link, wrist gripper; 3 concentric joints via connectors and mates |
| `six_axis_arm.ocad.d` | generated example | 7-part six-axis arm: turntable yaw, shoulder and elbow pitch, wrist roll and pitch, flange roll; 12 connectors, 6 revolute joints with limits |
| `robot_arm_assembly_drawing.ocad.d` | generated example | A4 front-view drawing of the arm assembly with a model-driven 160 mm upper-arm dimension |
| `robot_joint_actuator.ocad.d` | `musubicad new <path> robot-joint` | 22 nodes: stepped hubs, shaft/counterbore cuts, 8-hole PCD, 6 ribs, mirrored ears and holes; the plate resizes about the hub axis and the ears follow its edge |
| `bearing_carrier.ocad.d` | `musubicad new <path> bearing-carrier` | Base extrude, joined hub, through bore, four-hole circular cut pattern |
| `bracket.ocad.d` | `musubicad new <path>` | Sketch, extrude, hole (`face_ref`) |
| `semantic_bracket_drawing.ocad.d` | `musubicad new <path> drawing` plus semantic dimension patch | A4 front view with an 80 mm width bound to the referenced part's semantic edge; parameter edits update the measurement |
| `bracket_boss_join.ocad.d` | `musubicad new <path> boss-join` | + extrude join onto plate |
| `bracket_face_pin.ocad.d` | `musubicad new <path> face-pin` | + sketch-on-face pin (`face_ref` workplane) |
| `bracket_edge_fillet.ocad.d` | `musubicad new <path> edge-fillet` | + single-edge fillet (`edge_ref`) |
| `bracket_hole_row.ocad.d` | `musubicad new <path> hole-row` | + linear cut pattern, `hole_pitch` param |
| `bracket_hole_ring.ocad.d` | `musubicad new <path> hole-ring` | + circular cut pattern |
| `bracket_pin_row.ocad.d` | `musubicad new <path> pin-row` | + linear union pattern on plate |
| `bracket_pin_ring.ocad.d` | `musubicad new <path> pin-ring` | + circular union pattern on plate |
| `bracket_pin_mirror.ocad.d` | `musubicad new <path> pin-mirror` | + mirror pattern, `plane_face_ref` |
| `revolve_bushing.ocad.d` | `musubicad new <path> revolve-bushing` | Revolve bushing (XY profile, Y axis, 360°) |
| `revolve_sector.ocad.d` | `musubicad new <path> revolve-sector` | Half bushing sector (180°) |
| `sketch_constraints_regression.ocad.d` | solver regression fixture | Equal line/circle/arc targets, Parallel/Perpendicular combination, and under/fully/over/contradictory cases |

See [docs/examples/patterns.md](../docs/examples/patterns.md) for a full cut vs union comparison table.

### Semantic drawing dimension

The semantic example stores `ref:edge:bracket_top_front` without measurement
coordinates. Regeneration measures the final OCCT edge and reports provenance.
Missing or ambiguous references refuse regeneration, verified patches and export.
Try parameter edits on a copy of the example:

```bash
cp -r examples/semantic_bracket_drawing.ocad.d /tmp/semantic-bracket.ocad.d
musubicad regen /tmp/semantic-bracket.ocad.d
musubicad patch /tmp/semantic-bracket.ocad.d/parts/bracket.ocad.d examples/agent/bracket_width_100_patch.json
musubicad regen /tmp/semantic-bracket.ocad.d
musubicad export /tmp/semantic-bracket.ocad.d /tmp/semantic-bracket.svg
```

The first measurement is 0.08 m; the second is 0.10 m. The authored binding
remains unchanged. Use `agent/semantic_bracket_dimension_patch.json` to convert
the current `drawing` template's legacy width dimension through DesignPatch.

### Partial-occlusion drawing golden

The synthetic two-triangle HLR example is pinned as
[`partial-occlusion.svg`](../modules/drawing/tests/golden/partial-occlusion.svg).
Its long horizontal model edge is split into visible, hidden dashed, then
visible intervals at the projected occluder boundaries. Regenerate and verify
it with:

```bash
cargo test -p opencad-drawing partially_occluded_edges_match_svg_golden
```

### Sketch regression fixture

`sketch_constraints_regression.ocad.d` is a schema-compatible, expanded
`.ocad.d` example rather than a geometry-kernel golden. It keeps the design
graph inputs and canonical checksums under version control so repeated solves
can assert identical coordinates, DOF, and diagnostics. Validate it with:

```bash
cargo test -p opencad-file --test sketch_regression
```

The fixture intentionally records the serialized golden files and their
checksums. A checksum update is expected only when the canonical fixture
serialization changes; the reason for this golden is to detect accidental
solver or serialization drift, not to hide a schema change.

```bash
cargo run -p opencad-cli -- regen examples/bracket_hole_row.ocad.d
cargo run -p opencad-cli -- inspect examples/bracket.ocad.d
cargo run -p opencad-cli -- patch examples/bracket_hole_row.ocad.d examples/agent/spacing_expr_patch.json
```

## Agent API

See `agent/` for JSON-RPC payloads. Pipe them to `musubicad agent` on stdio.

### Inspect and repair a failed regeneration

[`agent/repair_shaft_bore_break_patch.json`](agent/repair_shaft_bore_break_patch.json)
breaks `robot_joint_actuator.ocad.d` (an 80 mm bore splits the part), and
[`agent/repair_shaft_bore_fix_patch.json`](agent/repair_shaft_bore_fix_patch.json)
repairs it. The walkthrough in
[`docs/examples/inspect-and-repair.md`](../docs/examples/inspect-and-repair.md)
finds the failing feature with `musubicad intent <path> regen`.

## Semantic TopoRef

[`topo-ref-semantic.json`](topo-ref-semantic.json) shows the existing persisted
TopoRef shape: `ref_id` and semantic producer/role/intent are identity, while
kernel IDs and geometric hints are fallback data. P5-001 keeps this JSON
schema-compatible and documents the runtime `TopoRefTolerancePolicy` and
history/sync migration path in [`docs/api/topo-ref.md`](../docs/api/topo-ref.md).

## Atomic patch and regeneration

`bracket.ocad.d` is the representative part fixture for the atomic patch
boundary. Rust callers can apply a multi-operation `DesignPatch` and validate
part regeneration with `opencad_desktop::apply_patch_and_regenerate`; the
candidate clone is committed only after regeneration succeeds, so a failure
leaves the serialized fixture unchanged.

### Review a larger hole

[`agent/review_hole_diameter_patch.json`](agent/review_hole_diameter_patch.json)
enlarges the bracket hole from 10 mm to 12 mm. The outside stays the same, so the
review shows a change you could miss in a picture:

```bash
musubicad review examples/bracket.ocad.d \
  examples/agent/review_hole_diameter_patch.json --output review-hole
```

Measured with OpenCASCADE 8.0.0, the mass falls from 76.49 g to 75.93 g, a change of
-0.00055983 kg. The patch promises a change between -0.00057 kg and -0.00055 kg and
the review fails outside that range. The bounds stay 80 × 60 × 6 mm and the source
document is not written.

The same validated candidate path drives dry-run and apply for the assembly and
drawing fixtures `assembly_two_brackets.ocad.d` and
`bracket_front_view.ocad.d`. Assembly and drawing operations require their
corresponding model context and appear in the semantic diff before apply.

`assembly_two_brackets.ocad.d` also exercises the P5-004 child-reference
contract: paths are relative to the assembly root, loaded document IDs and
kinds must match each component, and regenerated bodies remain disposable.
Focused assembly tests cover canonical aliases, path/symlink escape, nested
cycles, sibling reuse, localized failure, retry, and the explicit `m`/`m³`
interference policy documented in
[`docs/api/assembly.md`](../docs/api/assembly.md).

`library_brackets.ocad.d` is the same two-bracket assembly with its bracket
taken from a project part library (ADR-113, MCAD-P18-004). Its root holds
`musubicad-lib-table.json`, which pins the library `basic` at
`libs/basic/library.ocad-lib.json`, and the component references
`basic:bracket` instead of a path. The library exposes `thickness` (4–12 mm)
and `hole_diameter` (8 or 10 mm); the right instance overrides
`thickness` to `12 mm` (MCAD-P18-005) while the left keeps the 6 mm default.
`musubicad regen` resolves both through the pinned table, and the total volume
equals one 6 mm and one 12 mm bracket.
Editing any file under `libs/basic/` without re-pinning makes the bracket
instances fail instead of regenerating stale content.

`fastened_plate.ocad.d` fastens an 80 x 60 x 6 mm plate with four screws from
the project library `fasteners` (ADR-113, MCAD-P18-008). The entry
`fasteners:iso4762_screw` is a simplified ISO 4762 socket head cap screw:
a head 1.5 d across and d tall, plus a shank of diameter d. The socket and
thread are omitted, so the volume is exactly π/4 · (2.25 d² · d + d² · length).
It exposes `nominal_d` (3 or 4 mm) and `length` (6–20 mm). Two screws keep the
M3 x 10 default and two override `length` to `12 mm`. They sit with their
heads on the plate and their shanks in 3.4 mm clearance holes, without
interference. `fastened_plate.bom.json` and `fastened_plate.bom.csv` are its
committed BOM: the plate, two M3 x 10 screws and two `length=12 mm` screws on
separate lines.

```bash
musubicad lib search "cap screw" --project-root examples/fastened_plate.ocad.d
musubicad lib show fasteners:iso4762_screw --project-root examples/fastened_plate.ocad.d
musubicad lib verify --project-root examples/fastened_plate.ocad.d
musubicad bom examples/fastened_plate.ocad.d
```

Assemblies evaluate design assertions like parts do (MCAD-P10-001).
[`examples/agent/assembly_clearance_assertion_patch.json`](agent/assembly_clearance_assertion_patch.json)
adds two required assertions to the two-bracket assembly: zero interference
and two regenerated bodies. With them in place, a spacing change that makes
the brackets overlap is refused and the file is left unchanged:

```bash
cp -r examples/assembly_two_brackets.ocad.d /tmp/brackets.ocad.d
cargo run -p opencad-cli -- patch /tmp/brackets.ocad.d \
  examples/agent/assembly_clearance_assertion_patch.json
cargo run -p opencad-cli -- regen /tmp/brackets.ocad.d   # assertion ...: PASS
```

A later `set_mate_distance` of `0.01` m on `mate:spacing` fails with
`assertion:clearance (assembly interference count 1 <= 0)`.

### Six-axis arm

`six_axis_arm.ocad.d` reuses the planar arm's base, upper arm, forearm, and
gripper and adds a turntable, a wrist link, and a hand. Joint 1 turns the
turntable about the vertical axis, joints 2 and 3 pitch the shoulder and elbow
about horizontal axes, joint 4 rolls the wrist about the forearm, joint 5 pitches
the hand, and joint 6 rolls the gripper. Roll connectors use a symmetric frame
whose third row and column are both the link's `+Y`, so the joint axis is the
same whichever way it is read. Every placement is composed from its parent's
through coincident connector frames, so all concentric mates start with zero
residual, and exact OCCT interference detection reports no overlap. Regenerate
it with `cargo test -p opencad-assembly --test write_six_axis_arm -- --ignored`.

```bash
cargo run -p opencad-cli -- regen examples/six_axis_arm.ocad.d
cargo run -p opencad-cli -- animate-joints examples/six_axis_arm.ocad.d six_axis.gif \
  --pose base_yaw=60deg,shoulder=25deg,elbow=-30deg,wrist_roll=90deg
cargo run -p opencad-cli -- reach examples/six_axis_arm.ocad.d \
  --tool gripper --point 0,40,7mm --target 200,100,150mm
cargo run -p opencad-cli -- export examples/six_axis_arm.ocad.d urdf/six_axis_arm.urdf
```

The checked-in example includes the clearance patch
[`examples/agent/six_axis_arm_motion_clearance_patch.json`](agent/six_axis_arm_motion_clearance_patch.json)
(MCAD-P10-005): shoulder −60° to +80°, elbow −130° to +30°, and wrist
pitch −110° to +70°. Its required `motion_interference_at_most` assertion
checks 13 positions per joint and passes with zero interference across 78 poses.
The generator preserves these limits and the assertion. Regression tests
restore the historical unsafe limits in a temporary fixture and prove that
verified patches refuse the resulting collision without changing the file.

[ADR-033](../docs/adr/ADR-033-motion-interference.md) checks one joint at a time
with the others at rest. These samples do not certify continuous motion or
combined multi-joint poses. The GIF demonstrates joint motion within the limits;
its combined poses are not covered by the per-joint clearance assertion.

Regenerate the committed URDF (with its seven STL meshes), GIF, HTML viewer,
and viewer screenshot together:

```bash
bash docs/assets/generate-six-axis.sh
```

The screenshot requires Node, Playwright and Chromium; set
`PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH` to use a system browser. The generated
[`six-axis-arm.urdf`](../docs/assets/six-axis-arm.urdf) and
[`six-axis-viewer.html`](../docs/assets/six-axis-viewer.html) use the same
Design Graph as the GIF.

### Robot arm flagship assembly

`robot_arm_assembly.ocad.d` is a four-part articulated arm: a bolted base
pedestal, an upper link with shoulder/elbow hubs, a forearm link, and a wrist
gripper with two fingers. Its assembly declares six named connectors and three
concentric revolute joints (`mate:shoulder`, `mate:elbow`, `mate:wrist`), all
satisfied exactly at the authored pose, so the deterministic mate solver leaves
the -45° posed arm unchanged. Links are stacked along `+Z` so joint hubs touch
face-to-face; exact OCCT interference detection reports zero common volume.
Each part stays independently parametric (`upper_arm_length`, `forearm_length`,
`turret_height`, and so on). Regenerate and render it through the CLI, Agent
API, or the same `run_desktop_smoke` path as the other examples:

```bash
cargo run -p opencad-cli -- regen examples/robot_arm_assembly.ocad.d
cargo run -p opencad-cli -- screenshot examples/robot_arm_assembly.ocad.d arm.png
```

Export it as a robot description for simulators (ADR-028). The grounded base is
the root link, the three concentric mates become revolute joints about their
connector axes, each part becomes one STL next to the URDF, and masses and
inertia tensors come from the regenerated solids:

```bash
cargo run -p opencad-cli -- export examples/robot_arm_assembly.ocad.d urdf/robot_arm.urdf
cargo run -p opencad-cli -- animate-joints examples/robot_arm_assembly.ocad.d arm.gif \
  --pose shoulder=70deg,elbow=-80deg,wrist=45deg --pose shoulder=-60deg,elbow=110deg,wrist=-60deg
cargo run -p opencad-cli -- reach examples/robot_arm_assembly.ocad.d \
  --tool gripper --point 0,40,7mm --target 0,330,63mm
cargo run -p opencad-cli -- animate-sweep examples/robot_joint_actuator.ocad.d hub.gif \
  --param upper_hub_height --from 32mm --to 64mm --steps 14
```

The assembly declares joint limits (ADR-030): shoulder ±150°, elbow −100° to
+140°, wrist ±90°, measured from the authored pose, so the URDF joints are
`revolute` with `<limit>` elements. The URDF loads in MuJoCo 3.15 with three
limited hinge joints; link poses match the CAD placements to 1e-13 m and the
link masses sum to the assembly mass.

A ready-to-run agent review,
[`examples/agent/review_robot_arm_patch.json`](agent/review_robot_arm_patch.json),
reposes the elbow and wrist joints from -45° to -75° via two
`set_instance_placement` operations and checks `no_assembly_interference`. The
self-contained review bundle is pinned in `docs/assets/arm-review/`:

```bash
cargo run -p opencad-cli -- review examples/robot_arm_assembly.ocad.d \
  examples/agent/review_robot_arm_patch.json --output arm-review
```

`robot_arm_assembly_drawing.ocad.d` is a model-driven drawing of the same
assembly. Its A4 front view projects the posed arm at 0.5 scale and carries one
model-driven dimension (upper-arm reach 160 mm). The drawing references the
sibling assembly (`../robot_arm_assembly.ocad.d`) rather than copying it:

```bash
cargo run -p opencad-cli -- export \
  examples/robot_arm_assembly_drawing.ocad.d arm_front.svg
```

### Revision-guarded patches

Attach a complete-state optimistic-concurrency guard before sending a patch
through the Agent or file API:

```rust
let patch = DesignPatch::set_parameter("param:width", "100 mm")
    .with_revision_precondition(&snapshot)?;
```

`snapshot` is the immutable `DesignState` used to author the patch. The guard
is serialized as a `revision_equals` precondition and is refreshed by
`rebase_patch` when the patch is moved to a newer state.

The desktop parameter toolbar, `musubicad patch`, and
`opencad.patch_apply_document` all cross the same validated
`DesignPatch`/file boundary; the command-parity test exercises the desktop
path against a direct patch transaction.

## Plugin API contract example

[`plugin-example`](plugin-example) is a buildable linked feature-plugin crate.
Its checked-in manifest demonstrates the explicit Rust API version and schema used by
[`opencad-plugin-api`](../docs/api/plugin-api.md). The contract tests can be
run without OCCT, filesystem, or network service:

```bash
cargo test -p opencad-plugin-api
cargo test -p opencad-plugin-example
```

Feature and importer implementations return validated `DesignPatch` DTOs;
exporters receive immutable serializable state and return bytes. The example
declares `feature_patch`, so it passes the deterministic P4-002 registry policy.
Product integration is available through `musubicad plugin list`, `musubicad plugin
invoke`, `opencad.plugin_list`, and `opencad.plugin_invoke`. Copy the bracket
fixture before invoking a mutating example; the checked-in Agent invoke request
uses dry-run mode and points at `work/bracket.ocad.d`.

## Semantic-reference regeneration examples

[`bracket.ocad.d`](bracket.ocad.d),
[`bracket_edge_fillet.ocad.d`](bracket_edge_fillet.ocad.d), and
[`bracket_hole_row.ocad.d`](bracket_hole_row.ocad.d) exercise the source,
fillet, and pattern shapes used by the P5-002 reference-stability contract.
The OCCT integration harness also constructs the corresponding boolean-hole
and chamfer models, edits their unit-bearing parameters, and verifies that the
same semantic `ref_id` resolves to a face in the regenerated body:

```bash
cargo test -p opencad-feature --test occt_regen \
  occt_semantic_toporef_survives_boolean_fillet_chamfer_and_linear_pattern_edits
```

## Backend history

Desktop parameter edits use the same validated file-layer `DesignPatch` path
and return a serializable opaque `DocumentHistoryState`. Pass its `history`
field unchanged to the backend undo/redo operation; the complete Design Graph
document is restored, while viewport camera and selection remain outside the
history value. The focused round-trip and failure coverage lives in
`modules/file/src/history.rs`, `modules/desktop/src/parameters.rs`, and the
desktop/Agent command parity tests.

### Parametric datum plate

`datum_plate.ocad.d` is a 20 × 10 × 4 mm plate on a datum plane at z = 5 mm.
Its `offset` parameter moves the plane and plate together. A named +Y axis has
its x origin driven by `axis_x`; downstream revolves can use it through
`axis_feature`. Construction datums add no solid or mass. The complete example
is authored with `agent/create_datum_plate_patch.json`; refresh it using
`cargo test -p opencad-cli --test datum_example write_datum_example -- --ignored`.
See [the datum API](../docs/api/datums.md) for units and supported consumers.

### Draft plate

`draft_plate.ocad.d` is created by `agent/create_draft_plate_patch.json` via
structural DesignPatch. A 20×10×4 mm plate at z=5 mm uses a datum neutral
plane and a 5 degree inward draft on its semantic +x face. The volume is
793.0009069179 mm³. Change `draft_angle` to a negative angle for outward draft.
Only convex planar solids are supported; see `docs/api/draft.md` and ADR-036.

### Rib plate

`rib_plate.ocad.d` demonstrates a straight centreline rib on a rectangular
plate. The `rib_thickness` and `rib_height` parameters drive a `rib` feature
that expands `ent:rib_line`, extrudes along the sketch normal, and joins the
web to the base plate.

### Standard hole plate

`standard_hole_plate.ocad.d` is an 80 × 60 × 12 mm plate with an ISO 273 M6
normal-clearance hole (6.6 mm diameter) and an M6 coarse simplified tapped hole
(5 mm drill diameter, 1 mm pitch, 8 mm depth). `tap_drill` represents the drill
cylinder and thread designation; it does not model a helix. The structural source
is `agent/create_standard_hole_plate_patch.json`. Editing `tap_depth` changes the
blind hole while the standard diameter agreement remains enforced.

### Variable fillet plate

`variable_fillet_plate.ocad.d` is an 80 × 60 × 6 mm plate with one semantic front
edge rounded from 0.5 mm at lower X to 1.5 mm at higher X. The explicit linear
radius law uses fixed native OCCT interpolation; see ADR-038 for its tolerances.
Its source is `agent/create_variable_fillet_plate_patch.json`. Edit `end_radius`
through DesignPatch and verify regeneration and semantic provenance.

`body_boolean.ocad.d` combines two explicitly referenced existing extruded
bodies. `agent/create_body_boolean_patch.json` authors the entire graph through
DesignPatch. The 80 × 60 × 6 mm plate and 30 × 20 × 8 mm tool at (20,10,0) mm
have union/subtract/intersect volumes 30000/25200/3600 mm³. Empty results fail
closed in OCCT; Mock exercises graph and operation contracts.

`angular_plate_drawing.ocad.d` contains a semantic 90° plate-corner annotation
and its referenced 80 × 60 × 6 mm part under `parts/plate.ocad.d`. The two
`agent/create_angular_*_patch.json` files author the part and drawing through
DesignPatch. The 10 mm arc is a sheet-space radius at view scale 0.5; radians
are derived from current native straight edges, with SVG degree labels.

`radial_plate_drawing.ocad.d` is a self-contained drawing of an embedded cylinder
(radius 10 mm, height 6 mm), with semantic radius and diameter annotations. Create
both documents using `agent/create_radial_cylinder_patch.json` and
`agent/create_radial_drawing_patch.json`. `radial_plate_drawing.svg` shows derived
R 10.00 mm and ⌀ 20.00 mm leaders; source refs remain authored through regeneration.

`section_plate_drawing.ocad.d` contains a patch-authored 80 × 60 × 6 mm plate with
a 20 × 20 mm square through-hole and an XY slice at z = 3 mm. Its SVG shows two
exact closed contours and material hatching, with the hole clear. Fresh section
area is 0.0044 m² (4400 mm²); hatch spacing is 3 mm on the sheet at view scale 0.5.
Creation patches: `agent/create_section_plate_patch.json` and
`agent/create_section_drawing_patch.json`. Curved sections are deliberately refused.

`detail_plate_drawing.ocad.d` shows an 80 × 60 × 6 mm plate and a 2× detail of its
top-right corner. The parent scale is 0.5; the detail scale is 1.0, centered at
[150, 100] mm on the sheet, with a projected-model crop [60,40]–[90,70] mm. Its two
cropped edges are 20 mm long on the sheet. Creation patches:
`agent/create_detail_plate_patch.json` and `agent/create_detail_drawing_patch.json`.
`detail_plate_drawing.svg` includes a source rectangle and derived 2.00× label.

`title_plate_drawing.ocad.d` shows the same 80 × 60 × 6 mm plate with an explicitly
patch-authored title block. Its frame is 180 × 48 mm at 5 mm margins; metadata
includes drawing number MUSUBI-P12-005, revision A, authored date 2026-10-12 and
material Steel. The view starts above the block. Creation patch:
`agent/create_title_drawing_patch.json`, using the existing detail plate creation
patch for the embedded part. `title_plate_drawing.svg` is deterministic.

`printable_plate_drawing.ocad.d` is a patch-authored two-sheet version of the title
plate: A4 portrait and landscape, both at view scale 0.5. The embedded part is
created by the existing detail-plate patch; `agent/create_printable_drawing_patch.json`
rebuilds the drawing. `printable_plate_drawing.pdf` contains two vector pages with
embedded font subsets, explicit metadata and preserved paper sizes. Export uses
no timestamp/system font lookup; unsupported glyphs fail rather than being replaced.

### Single-sheet drawing DXF

`title_plate_drawing.dxf` and `section_plate_drawing.dxf` export the corresponding
patch-authored documents as UTF-8 millimetre drawing primitives (MCAD-P12-007).
Coordinates represent paper space with view scale applied; labels retain model
measurements. The section hatch leaves the square hole clear. Regenerate using
`musubicad export examples/title_plate_drawing.ocad.d examples/title_plate_drawing.dxf`
(and equivalently for the section). Independent audit:
`python -m pip install ezdxf==1.4.4 && python tools/test_drawing_dxf.py`.

### Nested assembly bill of materials

`bom_nested_assembly.ocad.d` contains two patterned subassemblies (three 80×60×6 mm
plates each) and one direct plate. Verified BOM output has two declared root
components, three top-level instances, one leaf-source row and seven plates.
`bom_nested_assembly.bom.json` records all structured instance paths; the CSV is
a parts table. The packed child `parts/sub.ocad` references the shared plate file.
Root and child are rebuilt by `create_bom_assembly_patch.json` and
`create_bom_subassembly_patch.json`. Regenerate tables with
`musubicad bom examples/bom_nested_assembly.ocad.d --output examples/bom_nested_assembly.bom.json`
(or `.csv`). Query through Agent/MCP for the same report; ADR-047.

### Explicit-unit DXF input

`import/plate_outline.dxf` is a millimetre 80×60 mm outline on `OUTLINE`, with text
on `LABELS`. Inspect units/layers before import and select only geometry.
`dxf_import_plate.ocad.d` stores the verified import and a 6 mm extrusion; its
volume is 28,800 mm³. `agent/create_dxf_import_plate_patch.json` rebuilds it from
an empty part. Import through `import-dxf`/Agent/MCP, retain history for undo/redo,
and add ordinary features through verified DesignPatch. See ADR-048.

### Closed cubic spline plate

`cubic_plate.ocad.d` is an exact closed non-rational cubic Bezier with stable
control references `[ent:p0,ent:p1,ent:p2,ent:p0]` and a 6 mm normal extrusion.
Parameters `a=b=40 mm` own the two control coordinates. Analytic volume is
1440 mm³, XY bounds are 17.777778 mm each, and XY centroid is 8.571429 mm.
`agent/create_cubic_plate_patch.json` reconstructs it through DesignPatch.
Edit `param:a` to `60 mm` without replacing point expressions; volume becomes
2160 mm³. General NURBS, knot/weight editing and open/mixed spans are deferred.
See ADR-057 and `docs/api/cubic-spline.md`; eval `cubic_edit_control` grades the
source IDs/expressions and independent analytic volume.

`physical_rectangular_revolve.ocad.d` demonstrates ADR-112's portable exact
annular-sector revolve. Reproduce it in an empty part with
`agent/physical_rectangular_revolve_patch.json` through verified DesignPatch.
The global XY rectangle x=15..25/y=-7..13 mm and associated x=5 mm +Y datum
axis make a 90 deg quarter bushing of radii 10/20 mm, height 20 mm and volume
1500*pi mm3. In one verified patch set axis_u=10 mm and turn_angle=180 deg:
volume becomes 2000*pi mm3, absolute bounds (-5,-7,-15)..(25,13,0) mm,
COM (10,3,-65/(3*pi)) mm. Preserve the datum/angle expressions and dependencies.
The independently graded MCP eval is `edit_physical_rectangular_revolve`;
`native_revolve_profile.ocad.d` holds the same rectangle and axis without a body, for
the [reviewed creation controls](native_revolve_profile.md) (P17-013).
`native_pattern_stock.ocad.d` holds a plate and one separate pin for the
[reviewed pattern controls](native_pattern_stock.md) (P17-019).
`native_loft_sections.ocad.d` holds block and bore outlines on three planes for the
[reviewed loft controls](native_loft_sections.md) (P17-014) and for
adding an [offset plane](native_offset_plane.md) (P17-026). The same outlines
show [joined and cut extrusions](native_extrude_steps.md) (P17-029).
`native_sweep_sketches.ocad.d` holds outlines and paths for the
[reviewed sweep controls](native_sweep_sketches.md) (P17-015).
