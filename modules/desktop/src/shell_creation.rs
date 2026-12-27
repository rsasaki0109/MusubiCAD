//! ADR-120: backend-owned open faces and verified shells of plain boxes.
use crate::edge_creation::{
    commit, corner_bounds, current_body, free_feature_id, positive_length, publish, reference,
    regenerated, SharedPart, POSITION_TOLERANCE_M,
};
pub use crate::edge_creation::{BodyCorner, BodySide};
use crate::editor::{
    feature_tree, verified, verify_editor_document_native, EditorEvidence, FeatureEditResult,
};
use opencad_ai::{DesignPatch, FeaturePosition, PatchOperation};
use opencad_core::{Length, OpenCadError, Result};
use opencad_feature::{FeatureDefinition, FeatureNode, PartModel, ShellFeature};
use opencad_file::{
    apply_patch_to_document, document_design_state, read_ocad, DocumentHistory, OcadDocument,
};
use opencad_geometry::{BoundingBox, GeometryKernel, KernelBody, MassProperties, TopoRefKind};
use serde::{Deserialize, Serialize};
use std::f64::consts::FRAC_PI_4;

/// Relative to the volume of the body before shelling. Covers solver residue of
/// about 0.2 nm in constrained outlines.
const VOLUME_TOLERANCE: f64 = 1e-7;
/// Setbacks of one rounded corner along x and y must agree within this distance.
const CORNER_TOLERANCE_M: f64 = 1e-8;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ShellFaceChoice {
    pub face: BodySide,
    /// Centre of the outer face.
    pub center_m: [f64; 3],
}

/// The box that would be hollowed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ShellBody {
    pub target_feature: String,
    pub target_name: String,
    pub size_m: [f64; 3],
    /// Vertical corner radii in the order +x+y, -x+y, +x-y, -x-y; zero if sharp.
    pub corner_radii_m: [f64; 4],
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ShellCreationState {
    pub document_id: String,
    pub revision: String,
    pub suggested_feature_id: String,
    pub body: Option<ShellBody>,
    pub faces: Vec<ShellFaceChoice>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShellCreate {
    pub document_id: String,
    pub revision: String,
    /// Faces removed to form openings, without repeats.
    pub open_faces: Vec<BodySide>,
    /// Explicit length units or length parameter names.
    pub thickness: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ShellCreatePlan {
    pub create: ShellCreate,
    pub feature_id: String,
    pub body: ShellBody,
    pub thickness_m: f64,
    /// Size of the hollow, measured to the open faces.
    pub cavity_size_m: [f64; 3],
    pub removed_volume_m3: f64,
    pub volume_m3: f64,
    pub patch: DesignPatch,
    pub evidence: EditorEvidence,
}

fn invalid(message: &str) -> OpenCadError {
    OpenCadError::validation(format!("shell creation: {message}"))
}

/// Upright box whose vertical corners may be rounded.
#[derive(Clone)]
struct RoundedBox {
    bounds: BoundingBox,
    /// In the order of `BodyCorner::ALL`.
    radii: [f64; 4],
}

impl RoundedBox {
    /// Exact volume and first moment.
    fn moments(&self) -> (f64, [f64; 3]) {
        let size: [f64; 3] = std::array::from_fn(|i| self.bounds.max[i] - self.bounds.min[i]);
        let middle = |i: usize| (self.bounds.max[i] + self.bounds.min[i]) / 2.;
        let mut area = size[0] * size[1];
        let mut first = [area * middle(0), area * middle(1)];
        for (corner, r) in BodyCorner::ALL.into_iter().zip(self.radii) {
            // Material between the sharp corner and its quarter circle.
            let missing = r * r * (1. - FRAC_PI_4);
            area -= missing;
            for (i, side) in corner.sides().into_iter().enumerate() {
                let inward = -side.role().2 * r.powi(3) * (5. / 6. - FRAC_PI_4);
                first[i] -= missing * side.plane(&self.bounds) + inward;
            }
        }
        let volume = area * size[2];
        (
            volume,
            [first[0] * size[2], first[1] * size[2], volume * middle(2)],
        )
    }

    /// Space left inside walls of thickness `t`, or `None` if the walls meet.
    fn cavity(&self, open: &[BodySide], t: f64) -> Option<Self> {
        let mut inner = self.clone();
        for side in BodySide::ALL {
            if !open.contains(&side) {
                let (_, axis, sign) = side.role();
                if sign > 0. {
                    inner.bounds.max[axis] -= t;
                } else {
                    inner.bounds.min[axis] += t;
                }
            }
        }
        inner.radii = self.radii.map(|r| (r - t).max(0.));
        (0..3)
            .all(|i| inner.bounds.max[i] - inner.bounds.min[i] > POSITION_TOLERANCE_M)
            .then_some(inner)
    }

    fn rounded(&self) -> bool {
        self.radii.iter().any(|r| *r > 0.)
    }
}

fn matches(mass: &MassProperties, volume: f64, moment: [f64; 3], scale: f64, size: f64) -> bool {
    let slack = scale * VOLUME_TOLERANCE;
    mass.volume_m3.is_finite()
        && (mass.volume_m3 - volume).abs() <= slack
        && (0..3)
            .all(|i| (mass.volume_m3 * mass.center_of_mass[i] - moment[i]).abs() <= slack * size)
}

fn largest(bounds: &BoundingBox) -> f64 {
    (0..3)
        .map(|i| (bounds.max[i] - bounds.min[i]).max(bounds.max[i].abs()))
        .fold(0., f64::max)
}

/// Recognise a plain box from its corner points, then prove it by face count,
/// volume and first moment. Holes, steps, chamfers and drafts do not match.
fn recognise<K: GeometryKernel>(
    kernel: &K,
    body: &KernelBody,
    face_count: usize,
) -> Result<Option<RoundedBox>> {
    let Some(bounds) = corner_bounds(kernel, body) else {
        return Ok(None);
    };
    // Edge numbers are 1-based and dense (ADR-018).
    let points: Vec<[f64; 3]> = (1..)
        .map_while(|id| kernel.edge_endpoints(body, id).ok())
        .flatten()
        .collect();
    let mut radii = [0.; 4];
    for (radius, corner) in radii.iter_mut().zip(BodyCorner::ALL) {
        // Distance from the corner to the nearest point on each of its sides.
        let sides = corner.sides();
        let [a, b] = [0, 1].map(|i| {
            let (on, along) = (sides[i], sides[1 - i]);
            points
                .iter()
                .filter(|p| (p[i] - on.plane(&bounds)).abs() <= POSITION_TOLERANCE_M)
                .map(|p| (p[1 - i] - along.plane(&bounds)).abs())
                .fold(f64::INFINITY, f64::min)
        });
        if !a.is_finite() || (a - b).abs() > CORNER_TOLERANCE_M {
            return Ok(None);
        }
        *radius = if a <= CORNER_TOLERANCE_M { 0. } else { a };
    }
    let shape = RoundedBox { bounds, radii };
    if face_count != 6 + radii.iter().filter(|r| **r > 0.).count() {
        return Ok(None);
    }
    let (volume, moment) = shape.moments();
    let mass = kernel.mass_properties(body, 1.)?;
    let size = largest(&shape.bounds);
    Ok(matches(&mass, volume, moment, volume, size).then_some(shape))
}

struct Admitted {
    body: ShellBody,
    shape: RoundedBox,
    faces: Vec<ShellFaceChoice>,
}

fn admitted<K: GeometryKernel>(
    doc: &OcadDocument,
    model: &PartModel,
    kernel: &K,
) -> Result<Option<Admitted>> {
    let Some((target, body)) = current_body(doc, model) else {
        return Ok(None);
    };
    let nodes: Vec<FeatureNode> = model.nodes.values().cloned().collect();
    let found =
        opencad_feature::face_discover::discover_face_refs_from_body(kernel, &body, &nodes)?;
    let mut ids: Vec<u64> = found.iter().map(|f| f.kernel_face_id).collect();
    ids.sort_unstable();
    ids.dedup();
    let Some(shape) = recognise(kernel, &body, ids.len())? else {
        return Ok(None);
    };
    let middle: [f64; 3] =
        std::array::from_fn(|i| (shape.bounds.max[i] + shape.bounds.min[i]) / 2.);
    let faces = BodySide::ALL
        .into_iter()
        // A rounded side has no plain outline to open.
        .filter(|side| side.role().1 == 2 || !shape.rounded())
        .map(|face| {
            let mut center_m = middle;
            center_m[face.role().1] = face.plane(&shape.bounds);
            ShellFaceChoice { face, center_m }
        })
        .collect();
    Ok(Some(Admitted {
        body: ShellBody {
            target_name: model.nodes[&target].name.clone(),
            target_feature: target,
            size_m: std::array::from_fn(|i| shape.bounds.max[i] - shape.bounds.min[i]),
            corner_radii_m: shape.radii,
        },
        shape,
        faces,
    }))
}

fn empty_state(doc: &OcadDocument) -> Result<ShellCreationState> {
    Ok(ShellCreationState {
        document_id: doc.metadata.id.as_str().into(),
        revision: feature_tree(doc)?.revision,
        suggested_feature_id: free_feature_id(doc, "shell")?,
        body: None,
        faces: Vec::new(),
    })
}

pub fn shell_creation_state_with_kernel<K: GeometryKernel>(
    doc: &OcadDocument,
    kernel: &K,
) -> Result<ShellCreationState> {
    form_state(&SharedPart::new(doc, kernel))
}

pub(crate) fn form_state<K: GeometryKernel>(part: &SharedPart<K>) -> Result<ShellCreationState> {
    let mut state = empty_state(part.doc)?;
    if let Some(found) = admitted(part.doc, part.model()?, part.kernel)? {
        state.body = Some(found.body);
        state.faces = found.faces;
    }
    Ok(state)
}

pub fn inspect_document_shell_creation(path: &str) -> Result<ShellCreationState> {
    shell_creation_state_with_kernel(
        &read_ocad(path)?,
        &opencad_kernel_occt::OcctGeometryKernel::new(),
    )
}

pub fn plan_shell_create_with_kernel<K: GeometryKernel>(
    doc: &OcadDocument,
    create: &ShellCreate,
    kernel: &K,
) -> Result<ShellCreatePlan> {
    let state = empty_state(doc)?;
    if create.document_id != state.document_id || create.revision != state.revision {
        return Err(invalid("stale or foreign document"));
    }
    if create.name.trim().is_empty() {
        return Err(invalid("name is required"));
    }
    // One canonical order keeps equal requests byte-identical.
    let open: Vec<BodySide> = BodySide::ALL
        .into_iter()
        .filter(|side| create.open_faces.contains(side))
        .collect();
    if open.is_empty() || open.len() != create.open_faces.len() {
        return Err(invalid("choose at least one open face, each only once"));
    }
    let thickness_m = positive_length(doc, &create.thickness, |problem| {
        invalid(&format!("thickness {problem}"))
    })?;
    let model = regenerated(doc, kernel)?;
    let found = admitted(doc, &model, kernel)?
        .filter(|found| {
            open.iter()
                .all(|side| found.faces.iter().any(|choice| choice.face == *side))
        })
        .ok_or_else(|| invalid("choose current faces from the list"))?;
    let target = found.body.target_feature.as_str();
    let cavity = found
        .shape
        .cavity(&open, thickness_m)
        .ok_or_else(|| invalid("the walls are too thick to leave a hollow"))?;

    let mut operations = Vec::new();
    let mut open_face_refs = Vec::new();
    for side in &open {
        let (reference, adds) = reference(doc, TopoRefKind::Face, side.role().0, target)?;
        open_face_refs.push(reference.ref_id.as_str().to_string());
        if adds {
            operations.push(PatchOperation::AddSemanticRef {
                topo_ref: Box::new(reference),
            });
        }
    }
    operations.push(PatchOperation::AddFeature {
        node: FeatureNode::new(
            &state.suggested_feature_id,
            &create.name,
            FeatureDefinition::Shell(ShellFeature::new(
                target,
                Length::from_meters(thickness_m),
                Some(create.thickness.clone()),
                open_face_refs,
            )),
        ),
        position: FeaturePosition::end(),
    });
    let patch =
        DesignPatch::new(operations).with_revision_precondition(&document_design_state(doc))?;
    opencad_ai::ensure_patch_valid(&opencad_file::dry_run_patch_document(doc, &patch))?;
    let mut candidate = doc.clone();
    apply_patch_to_document(&mut candidate, &patch)?;
    let (evidence, after) = verified(&candidate, kernel)?;

    let output = after
        .model
        .outputs
        .get(&state.suggested_feature_id)
        .and_then(|o| o.body.clone())
        .ok_or_else(|| invalid("missing physical body"))?;
    let (full, full_moment) = found.shape.moments();
    let (hollow, hollow_moment) = cavity.moments();
    let volume_m3 = full - hollow;
    let moment = std::array::from_fn(|i| full_moment[i] - hollow_moment[i]);
    let mass = kernel.mass_properties(&output, 1.)?;
    let size = largest(&found.shape.bounds);
    if !matches(&mass, volume_m3, moment, full, size) {
        return Err(invalid(
            "the result does not have the requested uniform walls",
        ));
    }
    let bounds = corner_bounds(kernel, &output).ok_or_else(|| invalid("missing body corners"))?;
    if (0..3).any(|i| {
        (bounds.min[i] - found.shape.bounds.min[i]).abs() > CORNER_TOLERANCE_M
            || (bounds.max[i] - found.shape.bounds.max[i]).abs() > CORNER_TOLERANCE_M
    }) {
        return Err(invalid(
            "the outer size would change; keep more faces closed",
        ));
    }
    let mesh = kernel.tessellate(&output, &opencad_geometry::TessellationSettings::default())?;
    opencad_feature::seated_standard_hole::validate_owned_hole_mesh(&mesh).map_err(|_| {
        invalid("the display mesh fails at walls or inner corners this small; change the thickness")
    })?;
    Ok(ShellCreatePlan {
        create: create.clone(),
        feature_id: state.suggested_feature_id,
        cavity_size_m: std::array::from_fn(|i| cavity.bounds.max[i] - cavity.bounds.min[i]),
        body: found.body,
        thickness_m,
        removed_volume_m3: hollow,
        volume_m3,
        patch,
        evidence,
    })
}

pub fn apply_shell_create_with_kernel<K: GeometryKernel>(
    doc: &mut OcadDocument,
    create: &ShellCreate,
    history: &mut DocumentHistory,
    kernel: &K,
) -> Result<FeatureEditResult> {
    let plan = plan_shell_create_with_kernel(doc, create, kernel)?;
    commit(
        doc,
        &plan.patch,
        plan.evidence,
        history,
        "Create admitted shell",
    )
}

pub fn plan_document_shell_create(path: &str, create: &ShellCreate) -> Result<ShellCreatePlan> {
    let mut doc = read_ocad(path)?;
    let kernel = opencad_kernel_occt::OcctGeometryKernel::new();
    let mut plan = plan_shell_create_with_kernel(&doc, create, &kernel)?;
    apply_patch_to_document(&mut doc, &plan.patch)?;
    plan.evidence = verify_editor_document_native(&doc)?;
    Ok(plan)
}

pub fn apply_document_shell_create(
    path: &str,
    create: &ShellCreate,
    history: Option<DocumentHistory>,
) -> Result<FeatureEditResult> {
    let mut doc = read_ocad(path)?;
    let kernel = opencad_kernel_occt::OcctGeometryKernel::new();
    let mut history = history.unwrap_or_default();
    let result = apply_shell_create_with_kernel(&mut doc, create, &mut history, &kernel)?;
    publish(path, &doc, &create.document_id, &create.revision)?;
    Ok(result)
}
