# Feature Modeling

Parametric features live in `opencad-feature` and execute through the kernel-neutral `GeometryKernel` trait.

## Pipeline

```mermaid
flowchart LR
    Sketch[Solved Sketch] --> Profile[Closed Profile]
    Profile --> Wire[KernelWire]
    Wire --> Extrude[ExtrudeFeature]
    Extrude --> Body[KernelBody]
```

1. Sketches are solved and profiles detected in `opencad-sketch`.
2. `profile_to_solved()` converts a closed profile into `SolvedSketch`.
3. `GeometryKernel::make_wire_from_sketch()` builds a wire.
4. `ExtrudeFeature` calls `extrude()` and stores the resulting `KernelBody`.

## Core types

| Type | Role |
|---|---|
| `FeatureDefinition` | Serializable sketch / extrude payload |
| `FeatureNode` | Feature id, name, definition |
| `FeatureRegistry` | Dispatches executors by feature type |
| `PartModel` | Feature graph + sketches + regen outputs |
| `RegenContext` | Kernel + prior feature outputs |
| `RegenerationTrace` | Serializable execution order, call counts, timing, and logical output hashes |

## Regeneration

```rust
let mut model = bracket_base_plate()?;
let kernel = OcctGeometryKernel::new();
let registry = FeatureRegistry::with_defaults();
model.regenerate(&kernel, &registry)?;
```

Features run in topological order from `FeatureGraph::recompute_order()`. Suppressed features are skipped.

The pipeline observes every kernel-neutral call through
`CountingGeometryKernel`. Logical output hashes contain canonical feature input
and upstream output hashes, never disposable kernel handles. Trace identity
excludes wall-clock time. Change-impact prediction lives in `opencad-ai`, reads
the Feature Graph without invoking geometry, and cannot mutate dirty state.
Incremental output reuse is intentionally a later phase: MCAD-P6-001 establishes
the evidence oracle before MCAD-P6-002 changes which nodes execute.

The flagship `robot_joint_actuator_housing()` example exercises a 22-node
modifying chain: base extrusion → stepped joined hubs → shaft bore → bearing
counterbore → eight-hole circular cut → six-rib circular union → mirrored
mounting ears → mirrored mounting-hole cut. Its 19 explicit-unit parameters
come from `robot_joint_housing_parameters()`. OCCT regression changes the upper
hub height while proving every downstream interface regenerates successfully.

## Supported feature types

| type | Description |
|---|---|
| `sketch` | 2D profile source |
| `extrude` | Boss / cut / join from sketch |
| `revolve` | Solid of revolution from sketch profile |
| `hole` | Sketch-driven cut |
| `fillet` | Edge rounding |
| `chamfer` | Edge chamfer |
| `linear_pattern` | Translate + union/cut repeated copies of a source body |
| `circular_pattern` | Rotate + union/cut repeated copies around an axis |
| `mirror_pattern` | Mirror + union/cut a source body across a plane |

### Extrude operations

| `operation` | Description |
|---|---|
| `new_body` | Create a standalone solid (default) |
| `cut` | Subtract extruded volume from `target_feature` |
| `join` | Fuse extruded volume onto `target_feature` |

```json
{
  "type": "extrude",
  "sketch_feature": "feature:sketch_boss",
  "profile_ref": "sketch:boss/profile:outer",
  "extent": { "type": "distance", "length": { "m": 0.006 } },
  "operation": "join",
  "target_feature": "feature:extrude_base",
  "length_expr": "thickness * 2"
}
```

### Revolve

Revolve sweeps a closed profile around an axis. `angle_rad` may be any value from 0 to 2π (360°). Omit or set to `6.283185307179586` for a full revolution.

```json
{
  "type": "revolve",
  "sketch_feature": "feature:sketch_profile",
  "profile_ref": "sketch:profile/profile:outer",
  "axis_origin_m": [0.0, 0.0, 0.0],
  "axis_direction_m": [0.0, 1.0, 0.0],
  "angle_rad": 3.141592653589793,
  "operation": "new_body"
}
```

Optional `angle_expr` resolves a parametric angle in radians before regeneration (e.g. `"revolve_angle_rad"`).

Profile sketches use a global workplane (`XY`, `YZ`, or `XZ`).

### Pattern options

- `operation`: `union` (default) or `cut`
- `target_feature`: required for `cut` — body to subtract from
- `target_feature`: optional for `union` — fuse patterned copies onto an existing body
- `spacing_expr`: linear pattern only — parametric spacing resolved before regen

```json
{
  "type": "linear_pattern",
  "source_feature": "feature:pin_tool",
  "target_feature": "feature:extrude_base",
  "operation": "union",
  "direction_m": [1.0, 0.0, 0.0],
  "spacing": { "type": "distance", "length": { "m": 0.02 } },
  "count": 2
}
```

```json
{
  "type": "linear_pattern",
  "source_feature": "feature:hole_mount",
  "target_feature": "feature:extrude_base",
  "operation": "cut",
  "direction_m": [1.0, 0.0, 0.0],
  "spacing": { "type": "distance", "length": { "m": 0.02 } },
  "spacing_expr": "hole_pitch",
  "count": 3
}
```

```json
{
  "type": "circular_pattern",
  "source_feature": "feature:boss",
  "target_feature": "feature:extrude_base",
  "operation": "union",
  "axis_origin_m": [0.04, 0.03, 0.0],
  "axis_direction_m": [0.0, 0.0, 1.0],
  "count": 4
}
```

```json
{
  "type": "circular_pattern",
  "source_feature": "feature:boss",
  "axis_origin_m": [0.0, 0.0, 0.0],
  "axis_direction_m": [0.0, 0.0, 1.0],
  "count": 4,
  "operation": "union"
}
```

```json
{
  "type": "mirror_pattern",
  "source_feature": "feature:boss",
  "plane_origin_m": [0.04, 0.0, 0.0],
  "plane_normal_m": [1.0, 0.0, 0.0],
  "operation": "union"
}
```

`plane_face_ref` resolves the mirror plane from a persisted `TopoRef` during regeneration (centroid + normal from `face_discoveries`). When set, `plane_origin_m` / `plane_normal_m` are ignored.

## Reference stability across regeneration

Semantic topology references retain their `ref_id` and semantic identity across
supported boolean-hole, fillet, chamfer, and linear-pattern parameter edits.
Kernel IDs are deterministic enumeration indices (ADR-018). A stored kernel ID
is checked against current discoveries and trusted only while it names a face
with the reference's role. Otherwise resolution uses the semantic/fingerprint
fallback rather than returning a stale index. Face derivation history is
reported per operation but no longer remaps stored IDs. The OCCT-backed contract test is
`occt_semantic_toporef_survives_boolean_fillet_chamfer_and_linear_pattern_edits`.

```json
{
  "type": "mirror_pattern",
  "source_feature": "feature:pin_tool",
  "plane_face_ref": "ref:face:bracket_top",
  "target_feature": "feature:extrude_base",
  "operation": "union"
}
```

Holes may target a face by `face_ref` instead of only `target_feature`. When `semantic_refs` are present, the kernel face is resolved from discovery data; otherwise `target_feature` is used as a fallback.

### Sketch-on-face

Sketches may use a `face_ref` workplane so profile coordinates are local to a resolved face (centroid origin, in-plane axes). Extrude and hole features map the profile onto that face and sweep along the face normal (cuts use the inward direction).

```json
{
  "id": "sketch:face_pin",
  "workplane": {
    "type": "face_ref",
    "face_ref": "ref:face:bracket_top"
  }
}
```

```json
{
  "type": "hole",
  "face_ref": "ref:face:bracket_top",
  "target_feature": "feature:extrude_base",
  "sketch_feature": "feature:sketch_hole",
  "profile_ref": "sketch:hole/profile:outer"
}
```

### Edge ref for fillet / chamfer

Fillet and chamfer features may target a single persisted edge via `edge_ref`. During regeneration, edge discoveries match the semantic role (e.g. `top@+y` for the front top perimeter edge on the bracket plate).
A `top@...` role names the longest open edge at the highest Z of the target body
on that side. If there is none, regeneration fails; no lower edge is used
instead (MCAD-P17-023). A corner role such as `+x@+y` names the one straight
vertical edge where two outer sides meet, and fails if there is none or more
than one ([ADR-119](../adr/ADR-119-vertical-corner-edge-roles.md)).

```json
{
  "type": "fillet",
  "target_feature": "feature:hole_mount",
  "edge_ref": "ref:edge:bracket_top_front",
  "radius": { "m": 0.001 },
  "radius_expr": "fillet_radius"
}
```

`face_ref` still selects all edges on a resolved face perimeter. `edge_ref` selects one edge only.

## Rules

- OCCT types stay in `opencad-kernel-occt`.
- Feature code never imports `cadrum` or OCCT FFI.
- Sketches must be solved (literal point coordinates) before extrude.

## Further reading

- [Pattern examples](../examples/patterns.md)
- [Geometry kernel boundary](./geometry-kernel.md)
- [Design graph](./design-graph.md)


P16-004 / ADR-064 adds the closed countersink seat to seated standard holes.
The feature layer owns standard/circle/source/semantic validation and typed
angle expressions, derives frustum depth, then calls P16-011's transient
physical kernel operation. Independent polynomial excess-removal/first-moment
postconditions, closed output and cached ownership checks precede publication.
Counterbore source/execution stays explicit; both forms share DesignPatch gates
and default-refusing contexts. No document ownership crosses the kernel boundary.
