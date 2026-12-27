//! ADR-122: verified linear and circular patterns of a separate solid.
use crate::edge_creation::{
    commit, corner_bounds, free_feature_id, positive_length, publish, regenerated, SharedPart,
};
use crate::editor::{
    feature_tree, verified, verify_editor_document_native, EditorEvidence, FeatureEditResult,
};
use opencad_ai::{DesignPatch, FeaturePosition, PatchOperation};
use opencad_core::{Length, OpenCadError, Result};
use opencad_feature::{
    CircularPatternFeature, FeatureDefinition, FeatureNode, LinearPatternFeature, PartModel,
    PatternOperation,
};
use opencad_file::{
    apply_patch_to_document, document_design_state, read_ocad, DocumentHistory, OcadDocument,
};
use opencad_geometry::{BooleanOp, ExtrudeOperation, GeometryKernel, KernelBody};
use serde::{Deserialize, Serialize};
use std::f64::consts::TAU;

/// Largest number of copies, the original included.
pub const MAX_PATTERN_COUNT: u32 = 64;
/// Each copy must change the target by the same volume. Relative to that volume;
/// the body term covers kernel integration.
const COPY_TOLERANCE: f64 = 1e-6;
const BODY_TOLERANCE: f64 = 1e-10;
/// Smallest share of the source that must cut or add material.
const MIN_CHANGE: f64 = 1e-6;
/// The centre axis is rounded to this grid to drop bounding-box noise.
const AXIS_GRID_M: f64 = 1e-9;

/// Whether the copies are cut from the target or added to it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PatternMode {
    Cut,
    Join,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PatternDirection {
    #[serde(rename = "+x")]
    PlusX,
    #[serde(rename = "-x")]
    MinusX,
    #[serde(rename = "+y")]
    PlusY,
    #[serde(rename = "-y")]
    MinusY,
    #[serde(rename = "+z")]
    PlusZ,
    #[serde(rename = "-z")]
    MinusZ,
}

impl PatternDirection {
    fn unit(self) -> [f64; 3] {
        match self {
            Self::PlusX => [1., 0., 0.],
            Self::MinusX => [-1., 0., 0.],
            Self::PlusY => [0., 1., 0.],
            Self::MinusY => [0., -1., 0.],
            Self::PlusZ => [0., 0., 1.],
            Self::MinusZ => [0., 0., -1.],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum PatternLayout {
    Linear {
        direction: PatternDirection,
        /// Distance between neighbours: length units or length parameters.
        spacing: String,
    },
    /// Even steps of a full turn about the advertised vertical axis.
    Circular {},
}

/// A separate solid and the body it can be cut from or added to.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PatternChoice {
    pub source_feature: String,
    pub source_name: String,
    pub target_feature: String,
    pub target_name: String,
    pub source_volume_m3: f64,
    pub source_center_m: [f64; 3],
    /// Vertical axis through the middle of the target, for circular patterns.
    pub axis_origin_m: [f64; 3],
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PatternCreationState {
    pub document_id: String,
    pub revision: String,
    pub suggested_feature_id: String,
    pub max_count: u32,
    pub choices: Vec<PatternChoice>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PatternCreate {
    pub document_id: String,
    pub revision: String,
    pub source_feature: String,
    pub target_feature: String,
    pub mode: PatternMode,
    pub layout: PatternLayout,
    /// Number of copies, the original position included.
    pub count: u32,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PatternCreatePlan {
    pub create: PatternCreate,
    pub feature_id: String,
    pub choice: PatternChoice,
    pub spacing_m: Option<f64>,
    /// Volume that every copy removes or adds.
    pub volume_per_copy_m3: f64,
    /// Centre of the material changed by each copy.
    pub copy_centers_m: Vec<[f64; 3]>,
    pub volume_m3: f64,
    pub patch: DesignPatch,
    pub evidence: EditorEvidence,
}

fn invalid(message: &str) -> OpenCadError {
    OpenCadError::validation(format!("pattern creation: {message}"))
}

pub(crate) fn body(model: &PartModel, id: &str) -> Option<KernelBody> {
    model.outputs.get(id)?.body.clone()
}

/// Volume and first moment.
pub(crate) fn moments<K: GeometryKernel>(kernel: &K, body: &KernelBody) -> Result<(f64, [f64; 3])> {
    let mass = kernel.mass_properties(body, 1.)?;
    if !mass.volume_m3.is_finite() || mass.volume_m3 <= 0. {
        return Err(invalid("a body has no volume"));
    }
    Ok((
        mass.volume_m3,
        mass.center_of_mass.map(|c| c * mass.volume_m3),
    ))
}

/// Pairs of unused solids: a new-body extrusion and an earlier body.
fn choices<K: GeometryKernel>(
    doc: &OcadDocument,
    model: &PartModel,
    kernel: &K,
) -> Result<Vec<PatternChoice>> {
    let consumed: Vec<&str> = doc
        .feature_nodes
        .iter()
        .filter(|node| !node.suppressed)
        .flat_map(|node| node.definition.feature_inputs())
        .map(|(_, id)| id)
        .collect();
    let free: Vec<(&FeatureNode, KernelBody)> = doc
        .feature_graph
        .ordered_ids()
        .iter()
        .filter(|id| !consumed.contains(&id.as_str()))
        .filter_map(|id| {
            let node = doc.feature_nodes.iter().find(|n| &n.id == id)?;
            Some((node, body(model, id)?))
        })
        .filter(|(node, _)| !node.suppressed)
        .collect();
    let mut found = Vec::new();
    for (i, (source, source_body)) in free.iter().enumerate() {
        let FeatureDefinition::Extrude(extrude) = &source.definition else {
            continue;
        };
        if extrude.operation != ExtrudeOperation::NewBody {
            continue;
        }
        for (target, target_body) in &free[..i] {
            let Ok((volume, moment)) = moments(kernel, source_body) else {
                continue;
            };
            let bounds = kernel.bounding_box(target_body)?;
            let middle = |i: usize| {
                ((bounds.min[i] + bounds.max[i]) / 2. / AXIS_GRID_M).round() * AXIS_GRID_M
            };
            found.push(PatternChoice {
                source_feature: source.id.clone(),
                source_name: source.name.clone(),
                target_feature: target.id.clone(),
                target_name: target.name.clone(),
                source_volume_m3: volume,
                source_center_m: moment.map(|m| m / volume),
                axis_origin_m: [middle(0), middle(1), 0.],
            });
        }
    }
    Ok(found)
}

fn empty_state(doc: &OcadDocument) -> Result<PatternCreationState> {
    Ok(PatternCreationState {
        document_id: doc.metadata.id.as_str().into(),
        revision: feature_tree(doc)?.revision,
        suggested_feature_id: free_feature_id(doc, "pattern")?,
        max_count: MAX_PATTERN_COUNT,
        choices: Vec::new(),
    })
}

pub fn pattern_creation_state_with_kernel<K: GeometryKernel>(
    doc: &OcadDocument,
    kernel: &K,
) -> Result<PatternCreationState> {
    form_state(&SharedPart::new(doc, kernel))
}

pub(crate) fn form_state<K: GeometryKernel>(part: &SharedPart<K>) -> Result<PatternCreationState> {
    let mut state = empty_state(part.doc)?;
    state.choices = choices(part.doc, part.model()?, part.kernel)?;
    Ok(state)
}

pub fn inspect_document_pattern_creation(path: &str) -> Result<PatternCreationState> {
    pattern_creation_state_with_kernel(
        &read_ocad(path)?,
        &opencad_kernel_occt::OcctGeometryKernel::new(),
    )
}

/// Where copy `index` moves a point of the original.
struct Placement {
    direction: [f64; 3],
    spacing_m: Option<f64>,
    axis: [f64; 3],
    count: u32,
}

impl Placement {
    fn angle(&self, index: u32) -> f64 {
        TAU * f64::from(index) / f64::from(self.count)
    }

    fn point(&self, p: [f64; 3], index: u32) -> [f64; 3] {
        if let Some(spacing) = self.spacing_m {
            let step = spacing * f64::from(index);
            return std::array::from_fn(|i| p[i] + self.direction[i] * step);
        }
        let (sin, cos) = self.angle(index).sin_cos();
        let (x, y) = (p[0] - self.axis[0], p[1] - self.axis[1]);
        [
            self.axis[0] + cos * x - sin * y,
            self.axis[1] + sin * x + cos * y,
            p[2],
        ]
    }

    fn body<K: GeometryKernel>(
        &self,
        kernel: &K,
        source: &KernelBody,
        index: u32,
    ) -> Result<KernelBody> {
        if index == 0 {
            return Ok(source.clone());
        }
        match self.spacing_m {
            Some(spacing) => {
                let step = spacing * f64::from(index);
                kernel.translate_body(source.clone(), self.direction.map(|d| d * step))
            }
            None => kernel.rotate_body(source.clone(), self.axis, [0., 0., 1.], self.angle(index)),
        }
    }
}

/// Result of applying the copies one by one.
struct Applied {
    volume_m3: f64,
    moment: [f64; 3],
    per_copy_m3: f64,
    centers: Vec<[f64; 3]>,
}

/// Apply every copy on its own and require equal changes at the placed centres.
/// A copy that leaves the target, meets another copy or misses is refused.
fn apply_copies<K: GeometryKernel>(
    kernel: &K,
    mode: PatternMode,
    source: &KernelBody,
    target: &KernelBody,
    placement: &Placement,
) -> Result<Applied> {
    let (op, sign) = match mode {
        PatternMode::Cut => (BooleanOp::Subtract, -1.),
        PatternMode::Join => (BooleanOp::Union, 1.),
    };
    let (source_volume, _) = moments(kernel, source)?;
    let mut result = target.clone();
    let (mut volume, mut moment) = moments(kernel, target)?;
    let mut first: Option<(f64, [f64; 3])> = None;
    let mut centers = Vec::new();
    for index in 0..placement.count {
        let number = index + 1;
        let copy = placement.body(kernel, source, index)?;
        result = kernel.boolean(result, copy, op).map_err(|_| {
            invalid(&format!(
                "copy {number} does not touch the target or would split it"
            ))
        })?;
        let (next_volume, next_moment) = moments(kernel, &result)?;
        let change = sign * (next_volume - volume);
        if change <= source_volume * MIN_CHANGE {
            return Err(invalid(&format!(
                "copy {number} changes nothing on the target"
            )));
        }
        let center = std::array::from_fn(|i| sign * (next_moment[i] - moment[i]) / change);
        let (per_copy, origin) = *first.get_or_insert((change, center));
        let wanted = placement.point(origin, index);
        let slack = per_copy * COPY_TOLERANCE + next_volume.max(volume) * BODY_TOLERANCE;
        let reach = wanted.iter().fold(per_copy.cbrt(), |m, v| m.max(v.abs()));
        if (change - per_copy).abs() > slack
            || (0..3).any(|i| (center[i] - wanted[i]).abs() * per_copy > slack * reach * 4.)
        {
            return Err(invalid(&format!(
                "copy {number} meets another copy, an edge or other geometry; every copy must change the same volume"
            )));
        }
        centers.push(wanted);
        (volume, moment) = (next_volume, next_moment);
    }
    let (per_copy_m3, _) = first.ok_or_else(|| invalid("no copies"))?;
    Ok(Applied {
        volume_m3: volume,
        moment,
        per_copy_m3,
        centers,
    })
}

/// Number of the first copy of a stored pattern that changes the body by another
/// volume than the copies before it. Refuses a copy that changes nothing.
fn uneven_copy<K: GeometryKernel>(
    kernel: &K,
    model: &PartModel,
    definition: &FeatureDefinition,
) -> Result<Option<u32>> {
    let (source, target, operation, count) = match definition {
        FeatureDefinition::LinearPattern(d) => {
            (&d.source_feature, &d.target_feature, d.operation, d.count)
        }
        FeatureDefinition::CircularPattern(d) => {
            (&d.source_feature, &d.target_feature, d.operation, d.count)
        }
        _ => return Err(refused("only rows and rings have a count")),
    };
    let find = |id: &str| body(model, id).ok_or_else(|| refused("missing physical body"));
    let source = find(source)?;
    let (op, sign) = match operation {
        PatternOperation::Cut => (BooleanOp::Subtract, -1.),
        PatternOperation::Union => (BooleanOp::Union, 1.),
    };
    // Without a target the original is the first body and the copies join it.
    let (mut result, start) = match target {
        Some(target) => (find(target)?, 0),
        None => (source.clone(), 1),
    };
    let (mut volume, _) = moments(kernel, &result)?;
    let nothing = moments(kernel, &source)?.0 * MIN_CHANGE;
    let (mut first, mut uneven) = (None, None);
    for index in start..count {
        let number = index + 1;
        let copy = match definition {
            _ if index == 0 => source.clone(),
            FeatureDefinition::LinearPattern(d) => d.copy_at(kernel, source.clone(), index)?,
            FeatureDefinition::CircularPattern(d) => d.copy_at(kernel, source.clone(), index)?,
            _ => return Err(refused("only rows and rings have a count")),
        };
        result = kernel.boolean(result, copy, op).map_err(|_| {
            refused(&format!(
                "copy {number} does not touch the body or would split it"
            ))
        })?;
        let (next, _) = moments(kernel, &result)?;
        let change = sign * (next - volume);
        if change <= nothing {
            return Err(refused(&format!("copy {number} changes nothing")));
        }
        let per_copy = *first.get_or_insert(change);
        let slack = per_copy * COPY_TOLERANCE + next.max(volume) * BODY_TOLERANCE;
        if (change - per_copy).abs() > slack {
            uneven = uneven.or(Some(number));
        }
        volume = next;
    }
    Ok(uneven)
}

fn refused(message: &str) -> OpenCadError {
    OpenCadError::validation(format!("pattern count: {message}"))
}

/// Check pattern `id` after its count changed. Every copy must change the body,
/// and by the same volume if that was so in the model `before` builds.
pub(crate) fn verify_count<K: GeometryKernel>(
    kernel: &K,
    before: impl FnOnce() -> Result<PartModel>,
    after: &PartModel,
    id: &str,
) -> Result<()> {
    let uneven = |model: &PartModel| match model.nodes.get(id) {
        Some(node) if !node.suppressed => uneven_copy(kernel, model, &node.definition),
        _ => Ok(None),
    };
    if let Some(number) = uneven(after)? {
        if uneven(&before()?).is_ok_and(|found| found.is_none()) {
            return Err(refused(&format!(
                "copy {number} meets another copy, an edge or other geometry"
            )));
        }
    }
    Ok(())
}

pub fn plan_pattern_create_with_kernel<K: GeometryKernel>(
    doc: &OcadDocument,
    create: &PatternCreate,
    kernel: &K,
) -> Result<PatternCreatePlan> {
    let state = empty_state(doc)?;
    if create.document_id != state.document_id || create.revision != state.revision {
        return Err(invalid("stale or foreign document"));
    }
    if create.name.trim().is_empty() {
        return Err(invalid("name is required"));
    }
    if !(2..=MAX_PATTERN_COUNT).contains(&create.count) {
        return Err(invalid(&format!(
            "count must be from 2 to {MAX_PATTERN_COUNT}"
        )));
    }
    let model = regenerated(doc, kernel)?;
    let choice = choices(doc, &model, kernel)?
        .into_iter()
        .find(|c| {
            c.source_feature == create.source_feature && c.target_feature == create.target_feature
        })
        .ok_or_else(|| invalid("choose a current source and target from the list"))?;
    let operation = match create.mode {
        PatternMode::Cut => PatternOperation::Cut,
        PatternMode::Join => PatternOperation::Union,
    };
    let (direction, spacing_m, definition) = match &create.layout {
        PatternLayout::Linear { direction, spacing } => {
            let spacing_m = positive_length(doc, spacing, |problem| {
                invalid(&format!("spacing {problem}"))
            })?;
            let direction = direction.unit();
            let definition = FeatureDefinition::LinearPattern(LinearPatternFeature {
                source_feature: choice.source_feature.clone(),
                direction_m: direction,
                spacing: Length::from_meters(spacing_m),
                spacing_expr: Some(spacing.clone()),
                count: create.count,
                operation,
                target_feature: Some(choice.target_feature.clone()),
            });
            (direction, Some(spacing_m), definition)
        }
        PatternLayout::Circular {} => {
            let definition = FeatureDefinition::CircularPattern(CircularPatternFeature {
                source_feature: choice.source_feature.clone(),
                axis_origin_m: choice.axis_origin_m,
                axis_direction_m: [0., 0., 1.],
                count: create.count,
                operation,
                target_feature: Some(choice.target_feature.clone()),
            });
            ([0.; 3], None, definition)
        }
    };
    let placement = Placement {
        direction,
        spacing_m,
        axis: choice.axis_origin_m,
        count: create.count,
    };
    let missing = || invalid("missing physical body");
    let source = body(&model, &choice.source_feature).ok_or_else(missing)?;
    let target = body(&model, &choice.target_feature).ok_or_else(missing)?;
    let applied = apply_copies(kernel, create.mode, &source, &target, &placement)?;

    let patch = DesignPatch::new(vec![PatchOperation::AddFeature {
        node: FeatureNode::new(&state.suggested_feature_id, &create.name, definition),
        position: FeaturePosition::end(),
    }])
    .with_revision_precondition(&document_design_state(doc))?;
    opencad_ai::ensure_patch_valid(&opencad_file::dry_run_patch_document(doc, &patch))?;
    let mut candidate = doc.clone();
    apply_patch_to_document(&mut candidate, &patch)?;
    let (evidence, after) = verified(&candidate, kernel)?;
    let output = body(&after.model, &state.suggested_feature_id).ok_or_else(missing)?;
    let (volume, moment) = moments(kernel, &output)?;
    let slack = applied.volume_m3 * BODY_TOLERANCE + applied.per_copy_m3 * COPY_TOLERANCE;
    let bounds = corner_bounds(kernel, &output).ok_or_else(missing)?;
    let reach = (0..3)
        .map(|i| bounds.min[i].abs().max(bounds.max[i].abs()))
        .fold(0., f64::max);
    if (volume - applied.volume_m3).abs() > slack
        || (0..3).any(|i| (moment[i] - applied.moment[i]).abs() > slack * reach * 4.)
    {
        return Err(invalid(
            "the created feature differs from the reviewed copies",
        ));
    }
    let mesh = kernel.tessellate(&output, &opencad_geometry::TessellationSettings::default())?;
    opencad_feature::seated_standard_hole::validate_owned_hole_mesh(&mesh)
        .map_err(|_| invalid("the result has no closed display mesh"))?;
    Ok(PatternCreatePlan {
        create: create.clone(),
        feature_id: state.suggested_feature_id,
        choice,
        spacing_m,
        volume_per_copy_m3: applied.per_copy_m3,
        copy_centers_m: applied.centers,
        volume_m3: volume,
        patch,
        evidence,
    })
}

pub fn apply_pattern_create_with_kernel<K: GeometryKernel>(
    doc: &mut OcadDocument,
    create: &PatternCreate,
    history: &mut DocumentHistory,
    kernel: &K,
) -> Result<FeatureEditResult> {
    let plan = plan_pattern_create_with_kernel(doc, create, kernel)?;
    commit(
        doc,
        &plan.patch,
        plan.evidence,
        history,
        "Create admitted pattern",
    )
}

pub fn plan_document_pattern_create(
    path: &str,
    create: &PatternCreate,
) -> Result<PatternCreatePlan> {
    let mut doc = read_ocad(path)?;
    let kernel = opencad_kernel_occt::OcctGeometryKernel::new();
    let mut plan = plan_pattern_create_with_kernel(&doc, create, &kernel)?;
    apply_patch_to_document(&mut doc, &plan.patch)?;
    plan.evidence = verify_editor_document_native(&doc)?;
    Ok(plan)
}

pub fn apply_document_pattern_create(
    path: &str,
    create: &PatternCreate,
    history: Option<DocumentHistory>,
) -> Result<FeatureEditResult> {
    let mut doc = read_ocad(path)?;
    let kernel = opencad_kernel_occt::OcctGeometryKernel::new();
    let mut history = history.unwrap_or_default();
    let result = apply_pattern_create_with_kernel(&mut doc, create, &mut history, &kernel)?;
    publish(path, &doc, &create.document_id, &create.revision)?;
    Ok(result)
}
