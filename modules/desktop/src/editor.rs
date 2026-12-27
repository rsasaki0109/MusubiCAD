//! Backend-owned feature forms and verified part publication (ADR-058).

use crate::pattern_creation::{body, moments, MAX_PATTERN_COUNT};
use opencad_ai::{
    design_state_revision, AssertionContext, DesignPatch, FeaturePosition, PatchOperation,
};
use opencad_core::{DocumentKind, Length, OpenCadError, Result};
use opencad_feature::{
    ExtrudeFeature, FeatureDefinition, FeatureNode, FeatureRegistry, PartModel, RegenReport,
    StandardHoleSeat,
};
use opencad_file::{
    apply_patch_with_history, document_design_state, read_ocad, write_ocad, DocumentHistory,
    DocumentHistoryState, OcadDocument,
};
use opencad_geometry::{ExtrudeExtent, ExtrudeOperation, GeometryKernel};
use opencad_graph::{
    eval_length_expr_strict, evaluate_param_graph_strict, parameter_names_in_expr,
};
use serde::{Deserialize, Serialize};

/// Change in volume that counts as none, relative to the body's volume.
const UNCHANGED_TOLERANCE: f64 = 1e-9;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FeatureField {
    pub field: String,
    pub expr: String,
    pub unit_hint: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FeatureRow {
    pub id: String,
    pub name: String,
    pub feature_type: String,
    pub suppressed: bool,
    pub inputs: Vec<String>,
    pub fields: Vec<FeatureField>,
    pub closed_profiles: Vec<String>,
    /// Present for extrusions and holes; `set_extent` takes the same fields.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extent: Option<ExtrudeSides>,
    /// Copies of a row or ring, the original included; for `set_count`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub count: Option<u32>,
}

/// Where an extrusion runs, as a form gives it (ADR-147).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExtrudeSides {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub length_expr: String,
    /// For a cut, in place of `length_expr`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub through_all: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reversed: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub symmetric: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub back_length_expr: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FeatureTree {
    pub revision: String,
    /// Unused feature ID for the next `create_extrude`.
    pub suggested_extrude_id: String,
    pub rows: Vec<FeatureRow>,
}

pub use crate::loft_creation::LoftMode as ExtrudeMode;

fn is_new_body(mode: &ExtrudeMode) -> bool {
    *mode == ExtrudeMode::NewBody
}

/// Transport intent, not persisted source. Unknown fields refuse rather than
/// turning a misspelled form input into a different mutation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
pub enum FeatureEdit {
    CreateExtrude {
        id: String,
        name: String,
        sketch_feature: String,
        profile_ref: String,
        /// Left out for a cut through all.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        length_expr: String,
        /// Joins and cuts use the part's current body (ADR-128).
        #[serde(default, skip_serializing_if = "is_new_body")]
        mode: ExtrudeMode,
        /// Cut through the whole body, however thick it becomes (ADR-129).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        through_all: bool,
        /// Run the other way from the sketch plane (ADR-130).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        reversed: bool,
        /// Run the length, or through all, to each side of the sketch plane
        /// (ADR-131, ADR-146).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        symmetric: bool,
        /// Also run this length the other way (ADR-145).
        #[serde(default, skip_serializing_if = "String::is_empty")]
        back_length_expr: String,
    },
    /// Change where an existing extrusion or hole runs. It keeps its outline and
    /// result (ADR-147, ADR-148).
    SetExtent {
        id: String,
        extent: ExtrudeSides,
    },
    /// Change how many copies a row or ring has, the original included.
    SetCount {
        id: String,
        count: u32,
    },
    SetExpression {
        id: String,
        field: String,
        expr: String,
    },
    Move {
        id: String,
        position: FeaturePosition,
    },
    Suppress {
        id: String,
        suppressed: bool,
    },
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct EditorEvidence {
    pub no_op: bool,
    pub volume_m3: Option<f64>,
    pub bounds_size_m: Option<[f64; 3]>,
    pub regenerated: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FeatureEditPlan {
    pub revision: String,
    pub edit: FeatureEdit,
    pub patch: DesignPatch,
    pub evidence: EditorEvidence,
    /// Present for extrusions that join or cut the current body.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub combination: Option<ExtrudeCombination>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExtrudeCombination {
    pub target_feature: String,
    pub target_name: String,
    /// Volume of the extrusion alone.
    pub extrude_volume_m3: f64,
    /// Volume added to or removed from the part.
    pub changed_volume_m3: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FeatureEditResult {
    pub tree: FeatureTree,
    pub history: DocumentHistoryState,
    pub evidence: EditorEvidence,
}

fn part(doc: &OcadDocument) -> Result<()> {
    if doc.metadata.kind != DocumentKind::Part {
        return Err(OpenCadError::validation(
            "feature editor accepts only part documents",
        ));
    }
    Ok(())
}

fn degrees(expr: &Option<String>, radians: f64) -> String {
    expr.clone()
        .unwrap_or_else(|| format!("{} deg", radians.to_degrees()))
}

/// Fields of a feature that hold an angle.
const ANGLE_FIELDS: [&str; 3] = ["seat_included_angle", "draft_angle", "revolve_angle"];

fn editable_fields(definition: &FeatureDefinition) -> Vec<(&str, String)> {
    let millimetres = |expr: &Option<String>, value: f64| {
        expr.clone()
            .unwrap_or_else(|| format!("{} mm", value * 1000.0))
    };
    let extent_length = |e: &ExtrudeExtent| match e {
        ExtrudeExtent::Distance { length }
        | ExtrudeExtent::Reversed { length }
        | ExtrudeExtent::Symmetric { length }
        | ExtrudeExtent::TwoSided { length, .. } => Some(length.meters()),
        ExtrudeExtent::ThroughAll
        | ExtrudeExtent::ReversedThroughAll
        | ExtrudeExtent::ThroughAllBothSides => None,
    };
    let extent_field = |field, expr, extent| {
        extent_length(extent)
            .map(|value| (field, millimetres(expr, value)))
            .into_iter()
            .collect::<Vec<_>>()
    };
    let (field, expr, value) = match definition {
        FeatureDefinition::Extrude(d) => {
            let mut fields = extent_field("length_expr", &d.length_expr, &d.extent);
            if let ExtrudeExtent::TwoSided {
                back_length,
                back_length_expr,
                ..
            } = &d.extent
            {
                fields.push((
                    "back_length_expr",
                    millimetres(back_length_expr, back_length.meters()),
                ));
            }
            return fields;
        }
        FeatureDefinition::Hole(d) => return extent_field("depth_expr", &d.depth_expr, &d.depth),
        FeatureDefinition::StandardHole(d) => {
            return extent_field("depth_expr", &d.hole.depth_expr, &d.hole.depth)
        }
        FeatureDefinition::SeatedStandardHole(d) => {
            let mut fields = vec![(
                "bore_depth",
                millimetres(&d.bore_depth_expr, d.bore_depth.meters()),
            )];
            match &d.seat {
                StandardHoleSeat::Counterbore {
                    diameter,
                    depth,
                    diameter_expr,
                    depth_expr,
                } => fields.extend([
                    (
                        "seat_diameter",
                        millimetres(diameter_expr, diameter.meters()),
                    ),
                    ("seat_depth", millimetres(depth_expr, depth.meters())),
                ]),
                StandardHoleSeat::Countersink {
                    diameter,
                    included_angle,
                    diameter_expr,
                    included_angle_expr,
                } => fields.extend([
                    (
                        "seat_diameter",
                        millimetres(diameter_expr, diameter.meters()),
                    ),
                    (
                        "seat_included_angle",
                        degrees(included_angle_expr, included_angle.radians()),
                    ),
                ]),
            }
            return fields;
        }
        FeatureDefinition::Rib(d) => {
            let mut fields = vec![(
                "thickness_expr",
                millimetres(&d.thickness_expr, d.thickness.meters()),
            )];
            fields.extend(extent_field("length_expr", &d.length_expr, &d.extent));
            return fields;
        }
        FeatureDefinition::TaperedRib(d) => {
            return vec![
                (
                    "base_thickness",
                    millimetres(&d.base_thickness_expr, d.base_thickness.meters()),
                ),
                ("rib_height", millimetres(&d.height_expr, d.height.meters())),
                ("draft_angle", degrees(&d.angle_expr, d.angle.radians())),
            ]
        }
        FeatureDefinition::HelixSweep(d) => {
            return vec![
                ("pitch_expr", millimetres(&d.pitch_expr, d.pitch_m)),
                ("height_expr", millimetres(&d.height_expr, d.height_m)),
            ]
        }
        FeatureDefinition::Revolve(d) => {
            return vec![("revolve_angle", degrees(&d.angle_expr, d.angle_rad))]
        }
        FeatureDefinition::Draft(d) => {
            return vec![("draft_angle", degrees(&d.angle_expr, d.angle.radians()))]
        }
        FeatureDefinition::CylindricalDraft(d) => {
            return vec![("draft_angle", degrees(&d.angle_expr, d.angle.radians()))]
        }
        FeatureDefinition::Fillet(d) => ("radius_expr", &d.radius_expr, d.radius.meters()),
        FeatureDefinition::Chamfer(d) => ("distance_expr", &d.distance_expr, d.distance.meters()),
        FeatureDefinition::LinearPattern(d) => {
            ("spacing_expr", &d.spacing_expr, d.spacing.meters())
        }
        FeatureDefinition::Shell(d) => ("thickness_expr", &d.thickness_expr, d.thickness.meters()),
        _ => return Vec::new(),
    };
    vec![(field, millimetres(expr, value))]
}

/// The extent of an extrusion or hole, and the expression that drives it.
fn stored_extent(
    definition: &mut FeatureDefinition,
) -> Option<(&mut ExtrudeExtent, &mut Option<String>)> {
    match definition {
        FeatureDefinition::Extrude(def) => Some((&mut def.extent, &mut def.length_expr)),
        FeatureDefinition::Hole(def) => Some((&mut def.depth, &mut def.depth_expr)),
        FeatureDefinition::StandardHole(def) => {
            Some((&mut def.hole.depth, &mut def.hole.depth_expr))
        }
        _ => None,
    }
}

/// The form fields of a stored extrusion or hole.
fn extrude_sides(node: &FeatureNode) -> Option<ExtrudeSides> {
    let mut definition = node.definition.clone();
    let (extent, expr) = stored_extent(&mut definition)?;
    if let (ExtrudeExtent::ThroughAll, Some(expr)) = (&*extent, &*expr) {
        // An expression turns it into a distance.
        return Some(ExtrudeSides {
            length_expr: expr.clone(),
            ..ExtrudeSides::default()
        });
    }
    let mut sides = ExtrudeSides {
        reversed: extent.is_reversed(),
        through_all: matches!(
            extent,
            ExtrudeExtent::ThroughAll
                | ExtrudeExtent::ReversedThroughAll
                | ExtrudeExtent::ThroughAllBothSides
        ),
        symmetric: matches!(
            extent,
            ExtrudeExtent::Symmetric { .. } | ExtrudeExtent::ThroughAllBothSides
        ),
        ..ExtrudeSides::default()
    };
    for (field, expr) in editable_fields(&node.definition) {
        match field {
            "back_length_expr" => sides.back_length_expr = expr,
            _ => sides.length_expr = expr,
        }
    }
    Some(sides)
}

pub fn feature_tree(doc: &OcadDocument) -> Result<FeatureTree> {
    part(doc)?;
    let mut rows = Vec::new();
    for id in doc.feature_graph.ordered_ids() {
        let node = doc
            .feature_nodes
            .iter()
            .find(|n| &n.id == id)
            .ok_or_else(|| OpenCadError::not_found(format!("feature '{id}'")))?;
        let fields = editable_fields(&node.definition)
            .into_iter()
            .map(|(field, expr)| FeatureField {
                field: field.into(),
                expr,
                unit_hint: if ANGLE_FIELDS.contains(&field) {
                    "deg, rad, or angle parameter names".into()
                } else {
                    "mm, m, or length parameter names".into()
                },
            })
            .collect();
        let mut closed_profiles = Vec::new();
        // Creation deliberately accepts authored sketches only. Derived
        // projection editing belongs to a separate semantic binding command.
        if !node.suppressed {
            if let FeatureDefinition::Sketch(def) = &node.definition {
                if let Some(source) = doc.sketches.iter().find(|s| s.id.as_str() == def.sketch_id) {
                    let mut sketch = source.clone();
                    opencad_feature::sketch_bridge::prepare_sketch(&mut sketch)?;
                    closed_profiles = sketch
                        .profiles
                        .iter()
                        .filter(|p| p.is_closed())
                        .map(|p| p.id.clone())
                        .collect();
                }
            }
        }
        rows.push(FeatureRow {
            id: id.clone(),
            name: node.name.clone(),
            feature_type: node.definition.feature_type().into(),
            suppressed: node.suppressed,
            inputs: doc
                .feature_graph
                .dependency_edges()
                .iter()
                .filter(|e| &e.target == id)
                .map(|e| e.source.clone())
                .collect(),
            fields,
            closed_profiles,
            extent: extrude_sides(node),
            count: match &node.definition {
                FeatureDefinition::LinearPattern(d) => Some(d.count),
                FeatureDefinition::CircularPattern(d) => Some(d.count),
                _ => None,
            },
        });
    }
    Ok(FeatureTree {
        revision: design_state_revision(&document_design_state(doc))?,
        suggested_extrude_id: crate::edge_creation::free_feature_id(doc, "extrude")?,
        rows,
    })
}

pub fn list_document_features(path: &str) -> Result<FeatureTree> {
    feature_tree(&read_ocad(path)?)
}

fn admitted_length(doc: &OcadDocument, expr: &str) -> Result<f64> {
    let scope = evaluate_param_graph_strict(&doc.parameters)?;
    let names = parameter_names_in_expr(expr);
    if names.is_empty()
        && !expr
            .split(|c: char| !c.is_alphabetic())
            .any(|u| matches!(u, "mm" | "m" | "cm" | "in"))
    {
        return Err(OpenCadError::validation(
            "length input requires explicit units or length parameter names",
        ));
    }
    for name in names {
        if name.ends_with("_rad") || name.ends_with("_deg") || name.contains("angle") {
            return Err(OpenCadError::validation(
                "length input cannot reference an angle parameter",
            ));
        }
    }
    let value = eval_length_expr_strict(expr, &scope)?;
    if value <= 0.0 {
        return Err(OpenCadError::validation("feature length must be positive"));
    }
    Ok(value)
}

/// An angle in radians; the feature checks its own range.
fn admitted_angle(doc: &OcadDocument, expr: &str) -> Result<f64> {
    let names = parameter_names_in_expr(expr);
    let has_units = expr.split(|c: char| !c.is_alphabetic()).any(|u| {
        matches!(
            u,
            "deg" | "rad" | "degree" | "degrees" | "radian" | "radians"
        )
    });
    if names.is_empty() && !has_units {
        return Err(OpenCadError::validation(
            "angle input requires explicit units or angle parameter names",
        ));
    }
    if names
        .iter()
        .any(|name| !opencad_graph::param_eval::is_angle_parameter(name))
    {
        return Err(OpenCadError::validation(
            "angle input cannot reference a length parameter",
        ));
    }
    let scope = evaluate_param_graph_strict(&doc.parameters)?;
    opencad_graph::eval_angle_expr_strict(expr, &scope)
}

/// The extent a form describes. Only a cut can run through all.
fn admitted_extent(doc: &OcadDocument, sides: &ExtrudeSides, cut: bool) -> Result<ExtrudeExtent> {
    let ExtrudeSides {
        length_expr,
        through_all,
        reversed,
        symmetric,
        back_length_expr,
    } = sides;
    if *through_all && (!cut || !length_expr.is_empty()) {
        return Err(OpenCadError::validation(
            "through_all is for a cut, and replaces length_expr",
        ));
    }
    if *symmetric && *reversed {
        return Err(OpenCadError::validation("symmetric cannot be reversed"));
    }
    if !back_length_expr.is_empty() && (*reversed || *symmetric || *through_all) {
        return Err(OpenCadError::validation(
            "back_length_expr needs a length_expr, and cannot be reversed or symmetric",
        ));
    }
    if *through_all {
        return Ok(match (reversed, symmetric) {
            (true, _) => ExtrudeExtent::ReversedThroughAll,
            (_, true) => ExtrudeExtent::ThroughAllBothSides,
            _ => ExtrudeExtent::ThroughAll,
        });
    }
    let length = Length::from_meters(admitted_length(doc, length_expr)?);
    Ok(if !back_length_expr.is_empty() {
        ExtrudeExtent::TwoSided {
            length,
            back_length: Length::from_meters(admitted_length(doc, back_length_expr)?),
            back_length_expr: Some(back_length_expr.clone()),
        }
    } else if *symmetric {
        ExtrudeExtent::Symmetric { length }
    } else if *reversed {
        ExtrudeExtent::Reversed { length }
    } else {
        ExtrudeExtent::Distance { length }
    })
}

/// The new-body extrusion of an admitted profile.
fn admitted_extrude(
    doc: &OcadDocument,
    tree: &FeatureTree,
    sketch_feature: &str,
    profile_ref: &str,
    sides: &ExtrudeSides,
    cut: bool,
) -> Result<ExtrudeFeature> {
    if !tree
        .rows
        .iter()
        .any(|r| r.id == sketch_feature && r.closed_profiles.iter().any(|p| p == profile_ref))
    {
        return Err(OpenCadError::validation(
            "creation requires an admitted authored closed sketch profile",
        ));
    }
    let extent = admitted_extent(doc, sides, cut)?;
    let mut def = ExtrudeFeature::boss(sketch_feature, profile_ref, extent);
    def.length_expr = (!sides.through_all).then(|| sides.length_expr.clone());
    Ok(def)
}

fn current_tree(doc: &OcadDocument, revision: &str) -> Result<FeatureTree> {
    let tree = feature_tree(doc)?;
    if tree.revision != revision {
        return Err(OpenCadError::validation(
            "stale feature editor revision; refresh before editing",
        ));
    }
    Ok(tree)
}

/// Plan an extrusion that joins or cuts the current body; `None` for other edits.
fn combined_plan<K: GeometryKernel>(
    doc: &OcadDocument,
    revision: &str,
    edit: &FeatureEdit,
    kernel: &K,
) -> Result<Option<(FeatureEditPlan, Rebuilt)>> {
    let FeatureEdit::CreateExtrude {
        id,
        name,
        sketch_feature,
        profile_ref,
        length_expr,
        mode: mode @ (ExtrudeMode::Join | ExtrudeMode::Cut),
        through_all,
        reversed,
        symmetric,
        back_length_expr,
    } = edit
    else {
        return Ok(None);
    };
    let tree = current_tree(doc, revision)?;
    let def = admitted_extrude(
        doc,
        &tree,
        sketch_feature,
        profile_ref,
        &ExtrudeSides {
            length_expr: length_expr.clone(),
            through_all: *through_all,
            reversed: *reversed,
            symmetric: *symmetric,
            back_length_expr: back_length_expr.clone(),
        },
        *mode == ExtrudeMode::Cut,
    )?;
    let ((target_feature, target_name), solid) =
        crate::extrude_combination::combine(doc, kernel, (id, name), *mode, &def)?;
    let plan = FeatureEditPlan {
        revision: revision.into(),
        edit: edit.clone(),
        patch: solid.patch,
        evidence: solid.evidence,
        combination: Some(ExtrudeCombination {
            target_feature,
            target_name,
            extrude_volume_m3: solid.own_volume,
            changed_volume_m3: solid.changed_volume,
        }),
    };
    Ok(Some((plan, solid.part)))
}

/// Refuse a join or cut that no longer changes the body it works on.
fn changes_its_target<K: GeometryKernel>(model: &PartModel, id: &str, kernel: &K) -> Result<()> {
    let target = match model.nodes.get(id).map(|node| &node.definition) {
        Some(FeatureDefinition::Extrude(def)) => def.target_feature.as_deref(),
        Some(FeatureDefinition::Hole(def)) => Some(&*def.target_feature),
        Some(FeatureDefinition::StandardHole(def)) => Some(&*def.hole.target_feature),
        _ => None,
    };
    let volume = |id: &str| {
        body(model, id)
            .map(|body| moments(kernel, &body))
            .transpose()
            .map(|found| found.map(|(volume, _)| volume))
    };
    let target = target.map(volume).transpose()?;
    let (Some(Some(before)), Some(after)) = (target, volume(id)?) else {
        return Ok(()); // a new body, or suppressed
    };
    if (after - before).abs() <= before * UNCHANGED_TOLERANCE {
        return Err(OpenCadError::validation(
            "the feature would not change the body; try the other direction or a different length",
        ));
    }
    Ok(())
}

fn edit_patch(doc: &OcadDocument, revision: &str, edit: &FeatureEdit) -> Result<DesignPatch> {
    let tree = current_tree(doc, revision)?;
    let operation = match edit {
        FeatureEdit::CreateExtrude {
            id,
            name,
            sketch_feature,
            profile_ref,
            length_expr,
            // Combining bodies needs the kernel: see `combined_plan`.
            mode: _,
            through_all,
            reversed,
            symmetric,
            back_length_expr,
        } => {
            let def = admitted_extrude(
                doc,
                &tree,
                sketch_feature,
                profile_ref,
                &ExtrudeSides {
                    length_expr: length_expr.clone(),
                    through_all: *through_all,
                    reversed: *reversed,
                    symmetric: *symmetric,
                    back_length_expr: back_length_expr.clone(),
                },
                false,
            )?;
            PatchOperation::AddFeature {
                node: FeatureNode::new(id, name, FeatureDefinition::Extrude(def)),
                position: FeaturePosition::end(),
            }
        }
        FeatureEdit::SetExtent { id, extent } => {
            let node = doc
                .feature_nodes
                .iter()
                .find(|node| &node.id == id)
                .ok_or_else(|| OpenCadError::not_found(format!("feature '{id}'")))?;
            let mut definition = node.definition.clone();
            let hole = !matches!(definition, FeatureDefinition::Extrude(_));
            let cut = match &definition {
                FeatureDefinition::Extrude(def) => def.operation == ExtrudeOperation::Cut,
                _ => true,
            };
            let Some((stored, stored_expr)) = stored_extent(&mut definition) else {
                return Err(OpenCadError::validation(
                    "set_extent is for extrusions and holes without a seat",
                ));
            };
            // The same form keeps a stored number without an expression.
            if extrude_sides(node).as_ref() != Some(extent) {
                let admitted = admitted_extent(doc, extent, cut)?;
                if hole
                    && !matches!(
                        admitted,
                        ExtrudeExtent::Distance { .. }
                            | ExtrudeExtent::Symmetric { .. }
                            | ExtrudeExtent::ThroughAll
                    )
                {
                    return Err(OpenCadError::validation(
                        "a hole runs one way, or the same length to both sides",
                    ));
                }
                *stored = admitted;
                *stored_expr = (!extent.through_all).then(|| extent.length_expr.clone());
            }
            PatchOperation::ReplaceFeatureDefinition {
                id: id.clone(),
                definition,
            }
        }
        FeatureEdit::SetCount { id, count } => {
            if !(2..=MAX_PATTERN_COUNT).contains(count) {
                return Err(OpenCadError::validation(format!(
                    "count must be from 2 to {MAX_PATTERN_COUNT}"
                )));
            }
            let node = doc
                .feature_nodes
                .iter()
                .find(|node| &node.id == id)
                .ok_or_else(|| OpenCadError::not_found(format!("feature '{id}'")))?;
            let mut definition = node.definition.clone();
            match &mut definition {
                FeatureDefinition::LinearPattern(def) => def.count = *count,
                FeatureDefinition::CircularPattern(def) => def.count = *count,
                _ => {
                    return Err(OpenCadError::validation(
                        "set_count is for linear and circular patterns",
                    ))
                }
            }
            PatchOperation::ReplaceFeatureDefinition {
                id: id.clone(),
                definition,
            }
        }
        FeatureEdit::SetExpression { id, field, expr } => {
            if !tree
                .rows
                .iter()
                .any(|r| &r.id == id && r.fields.iter().any(|f| &f.field == field))
            {
                return Err(OpenCadError::validation(
                    "feature field is not admitted by the editor",
                ));
            }
            if ANGLE_FIELDS.contains(&field.as_str()) {
                admitted_angle(doc, expr)?;
            } else {
                admitted_length(doc, expr)?;
            }
            PatchOperation::SetFeatureExpr {
                feature_id: id.clone(),
                field: field.clone(),
                expr: expr.clone(),
            }
        }
        FeatureEdit::Move { id, position } => PatchOperation::MoveFeature {
            id: id.clone(),
            position: position.clone(),
        },
        FeatureEdit::Suppress { id, suppressed } => PatchOperation::SetFeatureSuppressed {
            id: id.clone(),
            suppressed: *suppressed,
        },
    };
    DesignPatch::new(vec![operation]).with_revision_precondition(&document_design_state(doc))
}

/// Verify an unpublished candidate, including suppressed input and required
/// assertion admission. Empty trees are valid editable states, not fake solids.
pub fn verify_editor_document<K: GeometryKernel>(
    doc: &OcadDocument,
    kernel: &K,
) -> Result<EditorEvidence> {
    Ok(verified(doc, kernel)?.0)
}

/// Evidence for a document and the part it was measured on. Further checks of
/// the same document use this part instead of building it again.
pub(crate) fn verified<K: GeometryKernel>(
    doc: &OcadDocument,
    kernel: &K,
) -> Result<(EditorEvidence, Rebuilt)> {
    source_checks(doc)?;
    let rebuilt = Rebuilt::new(doc, kernel)?;
    Ok((rebuilt.measured(doc, kernel)?, rebuilt))
}

/// Checks that need no geometry.
pub(crate) fn source_checks(doc: &OcadDocument) -> Result<()> {
    part(doc)?;
    opencad_ai::ensure_patch_valid(&opencad_file::dry_run_patch_document(
        doc,
        &DesignPatch::default(),
    ))?;
    for edge in doc.feature_graph.dependency_edges() {
        if doc
            .feature_nodes
            .iter()
            .any(|n| n.id == edge.source && n.suppressed)
            && doc
                .feature_nodes
                .iter()
                .any(|n| n.id == edge.target && !n.suppressed)
        {
            return Err(OpenCadError::validation(format!(
                "active feature '{}' consumes suppressed input '{}'",
                edge.target, edge.source
            )));
        }
    }
    Ok(())
}

/// One regeneration of a document. It belongs to the kernel that built it and
/// lives only as long as the request that asked for it.
pub(crate) struct Rebuilt {
    pub model: PartModel,
    report: RegenReport,
}

impl Rebuilt {
    pub fn new<K: GeometryKernel>(doc: &OcadDocument, kernel: &K) -> Result<Self> {
        let mut model = doc.clone().into_part_model();
        let report = model.regenerate(
            kernel,
            &FeatureRegistry::with_defaults(),
            Some(&doc.parameters),
            Some(&doc.semantic_refs),
        )?;
        Ok(Self { model, report })
    }

    /// The same verdict as `verify_editor_document` for the document this was
    /// built from.
    pub fn evidence<K: GeometryKernel>(
        &self,
        doc: &OcadDocument,
        kernel: &K,
    ) -> Result<EditorEvidence> {
        source_checks(doc)?;
        self.measured(doc, kernel)
    }

    fn measured<K: GeometryKernel>(
        &self,
        doc: &OcadDocument,
        kernel: &K,
    ) -> Result<EditorEvidence> {
        let (evidence, context) = self.evidence_and_context(doc, kernel)?;
        let conditions = crate::conditions::condition_rows(doc, &context);
        if let Some(problems) = crate::conditions::unmet(&conditions) {
            return Err(OpenCadError::validation(format!(
                "required editor candidate assertions failed. {problems}"
            )));
        }
        Ok(evidence)
    }

    /// Measurements of the part, without a verdict on its assertions.
    pub fn evidence_and_context<K: GeometryKernel>(
        &self,
        doc: &OcadDocument,
        kernel: &K,
    ) -> Result<(EditorEvidence, AssertionContext)> {
        let Self { model, report } = self;
        let values = evaluate_param_graph_strict(&doc.parameters)?;
        let mass = model
            .active_body()
            .map(|body| kernel.mass_properties(body, crate::DEFAULT_DENSITY_KG_PER_M3))
            .transpose()?;
        let bounds = model
            .active_body()
            .map(|body| kernel.bounding_box(body))
            .transpose()?;
        let size = bounds.map(|b| std::array::from_fn(|i| b.max[i] - b.min[i]));
        let evidence = EditorEvidence {
            no_op: false,
            volume_m3: mass.as_ref().map(|m| m.volume_m3),
            bounds_size_m: size,
            regenerated: report.regenerated.clone(),
        };
        let context = AssertionContext {
            parameter_values: values.into_iter().collect(),
            mass_kg: mass.map(|m| m.mass_kg),
            bounding_box_size_m: size,
            // A kernel body may be a compound; unavailable solid counts must fail closed.
            body_count: model.active_body().is_none().then_some(0),
            reference_provenance: report.reference_provenance.clone(),
            ..AssertionContext::default()
        };
        Ok((evidence, context))
    }

    /// The active body, if any, must have display triangles.
    pub fn has_display_mesh<K: GeometryKernel>(&self, kernel: &K) -> Result<()> {
        if let Some(body) = self.model.active_body() {
            let mesh =
                kernel.tessellate(body, &opencad_geometry::TessellationSettings::default())?;
            if mesh.triangle_count() == 0 {
                return Err(OpenCadError::validation(
                    "editor candidate has no display triangles",
                ));
            }
        }
        Ok(())
    }
}

pub fn plan_feature_edit_with_kernel<K: GeometryKernel>(
    doc: &OcadDocument,
    revision: &str,
    edit: FeatureEdit,
    kernel: &K,
) -> Result<FeatureEditPlan> {
    Ok(plan_and_part(doc, revision, edit, kernel)?.0)
}

/// The plan and, if it changes the document, the part that proves it.
fn plan_and_part<K: GeometryKernel>(
    doc: &OcadDocument,
    revision: &str,
    edit: FeatureEdit,
    kernel: &K,
) -> Result<(FeatureEditPlan, Option<Rebuilt>)> {
    if let Some((plan, part)) = combined_plan(doc, revision, &edit, kernel)? {
        return Ok((plan, Some(part)));
    }
    let patch = edit_patch(doc, revision, &edit)?;
    let dry_run = opencad_file::dry_run_patch_document(doc, &patch);
    opencad_ai::ensure_patch_valid(&dry_run)?;
    if dry_run.impact.no_op {
        let plan = FeatureEditPlan {
            revision: revision.into(),
            edit,
            patch,
            evidence: EditorEvidence {
                no_op: true,
                volume_m3: None,
                bounds_size_m: None,
                regenerated: Vec::new(),
            },
            combination: None,
        };
        return Ok((plan, None));
    }

    let mut candidate = doc.clone();
    opencad_file::apply_patch_to_document(&mut candidate, &patch)?;
    let (evidence, part) = verified(&candidate, kernel)?;
    if let FeatureEdit::SetExtent { id, .. } = &edit {
        changes_its_target(&part.model, id, kernel)?;
    }
    if let FeatureEdit::SetCount { id, .. } = &edit {
        let before = || crate::edge_creation::regenerated(doc, kernel);
        crate::pattern_creation::verify_count(kernel, before, &part.model, id)?;
    }
    let plan = FeatureEditPlan {
        revision: revision.into(),
        edit,
        patch,
        evidence,
        combination: None,
    };
    Ok((plan, Some(part)))
}

pub fn apply_feature_edit_with_kernel<K: GeometryKernel>(
    doc: &mut OcadDocument,
    revision: &str,
    edit: FeatureEdit,
    history: &mut DocumentHistory,
    kernel: &K,
) -> Result<FeatureEditResult> {
    Ok(apply_and_part(doc, revision, edit, history, kernel)?.0)
}

fn apply_and_part<K: GeometryKernel>(
    doc: &mut OcadDocument,
    revision: &str,
    edit: FeatureEdit,
    history: &mut DocumentHistory,
    kernel: &K,
) -> Result<(FeatureEditResult, Option<Rebuilt>)> {
    let (plan, part) = plan_and_part(doc, revision, edit, kernel)?;
    if plan.evidence.no_op {
        let result = FeatureEditResult {
            tree: feature_tree(doc)?,
            history: DocumentHistoryState::new(history.clone()),
            evidence: plan.evidence,
        };
        return Ok((result, None));
    }

    let mut candidate = doc.clone();
    let mut next_history = history.clone();
    apply_patch_with_history(
        &mut candidate,
        &plan.patch,
        &mut next_history,
        "Edit feature tree",
    )?;
    let result = FeatureEditResult {
        tree: feature_tree(&candidate)?,
        history: DocumentHistoryState::new(next_history.clone()),
        evidence: plan.evidence,
    };
    *doc = candidate;
    *history = next_history;
    Ok((result, part))
}

pub fn plan_document_feature_edit(
    path: &str,
    revision: &str,
    edit: FeatureEdit,
) -> Result<FeatureEditPlan> {
    let doc = read_ocad(path)?;
    let kernel = opencad_kernel_occt::OcctGeometryKernel::new();
    let (plan, part) = plan_and_part(&doc, revision, edit, &kernel)?;
    if let Some(part) = part {
        part.has_display_mesh(&kernel)?;
    }
    Ok(plan)
}

pub fn apply_document_feature_edit(
    path: &str,
    revision: &str,
    edit: FeatureEdit,
    history: Option<DocumentHistory>,
) -> Result<FeatureEditResult> {
    let mut doc = read_ocad(path)?;
    let before = feature_tree(&doc)?.revision;
    let kernel = opencad_kernel_occt::OcctGeometryKernel::new();
    let mut history = history.unwrap_or_default();
    let (result, part) = apply_and_part(&mut doc, revision, edit, &mut history, &kernel)?;
    if let Some(part) = part {
        part.has_display_mesh(&kernel)?;
    }
    if feature_tree(&read_ocad(path)?)?.revision != before {
        return Err(OpenCadError::validation(
            "document changed during editor verification",
        ));
    }
    if !result.evidence.no_op {
        write_ocad(path, &doc)?;
    }
    Ok(result)
}

/// Native publication also proves a disposable scene can be tessellated before
/// changing source. GPU rasterization remains a separate display operation.
pub fn verify_editor_document_native(doc: &OcadDocument) -> Result<EditorEvidence> {
    let kernel = opencad_kernel_occt::OcctGeometryKernel::new();
    let (evidence, part) = verified(doc, &kernel)?;
    part.has_display_mesh(&kernel)?;
    Ok(evidence)
}

/// Admit parameter units before the shared patch transaction. Position/offset
/// parameters may be zero or negative; feature lengths have their own bounds.
pub fn validate_editor_parameter_expression(
    doc: &OcadDocument,
    id: &str,
    expr: &str,
) -> Result<()> {
    let parameter = doc
        .parameters
        .get(id)
        .ok_or_else(|| OpenCadError::not_found(format!("parameter '{id}'")))?;
    let angle = parameter.name.ends_with("_rad")
        || parameter.name.ends_with("_deg")
        || parameter.name.contains("angle");
    let names = parameter_names_in_expr(expr);
    let has_units = expr.split(|c: char| !c.is_alphabetic()).any(|u| {
        if angle {
            matches!(
                u,
                "deg" | "rad" | "degree" | "degrees" | "radian" | "radians"
            )
        } else {
            matches!(u, "m" | "mm" | "cm" | "in")
        }
    });
    if names.is_empty() && !has_units {
        return Err(OpenCadError::validation(
            "parameter input requires explicit units or same-kind parameter names",
        ));
    }
    let scope = evaluate_param_graph_strict(&doc.parameters)?;
    if angle {
        opencad_graph::eval_angle_expr_strict(expr, &scope)?;
    } else {
        eval_length_expr_strict(expr, &scope)?;
    }
    Ok(())
}
