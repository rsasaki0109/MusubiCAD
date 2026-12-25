//! Compare a new lofted or swept solid with a prediction, then join or cut it
//! (ADR-123, ADR-125).
use crate::edge_creation::{corner_bounds, regenerated};
use crate::editor::{verify_editor_document, EditorEvidence};
use crate::loft_creation::LoftMode;
use crate::pattern_creation::{body, moments};
use opencad_ai::{DesignPatch, FeaturePosition, PatchOperation};
use opencad_core::{OpenCadError, Result};
use opencad_feature::{FeatureDefinition, FeatureNode, PartModel};
use opencad_file::{apply_patch_to_document, document_design_state, OcadDocument};
use opencad_geometry::{BooleanOp, ExtrudeOperation, GeometryKernel, KernelBody};

/// Added for the target when bodies are combined, relative to its volume.
const TARGET_TOLERANCE: f64 = 1e-9;

/// What the kernel must produce, computed from the sketches alone.
pub(crate) struct Predicted {
    pub volume: f64,
    pub moment: [f64; 3],
    /// Volume by which a correct kernel solid may differ.
    pub slack: f64,
}

pub(crate) struct Request<'a> {
    pub noun: &'a str,
    pub id: &'a str,
    pub name: &'a str,
    pub mode: LoftMode,
    /// The solid must match one of these.
    pub predicted: &'a [Predicted],
}

pub(crate) struct VerifiedSolid {
    pub own_volume: f64,
    pub changed_volume: f64,
    pub volume: f64,
    pub patch: DesignPatch,
    pub evidence: EditorEvidence,
}

/// The document with one appended feature, and that feature's patch.
fn candidate(
    doc: &OcadDocument,
    id: &str,
    name: &str,
    definition: FeatureDefinition,
) -> Result<(OcadDocument, DesignPatch)> {
    let patch = DesignPatch::new(vec![PatchOperation::AddFeature {
        node: FeatureNode::new(id, name, definition),
        position: FeaturePosition::end(),
    }])
    .with_revision_precondition(&document_design_state(doc))?;
    opencad_ai::ensure_patch_valid(&opencad_file::dry_run_patch_document(doc, &patch))?;
    let mut next = doc.clone();
    apply_patch_to_document(&mut next, &patch)?;
    Ok((next, patch))
}

pub(crate) fn verified_solid<K: GeometryKernel>(
    doc: &OcadDocument,
    model: &PartModel,
    kernel: &K,
    request: &Request,
    definition: impl Fn(ExtrudeOperation, Option<String>) -> FeatureDefinition,
) -> Result<VerifiedSolid> {
    let Request { noun, id, name, .. } = *request;
    let invalid = |message: &str| OpenCadError::validation(format!("{noun} creation: {message}"));
    let missing = || invalid("missing physical body");
    let reach = |output: &KernelBody| -> Result<f64> {
        let bounds = corner_bounds(kernel, output).ok_or_else(missing)?;
        Ok((0..3)
            .map(|i| bounds.min[i].abs().max(bounds.max[i].abs()))
            .fold(0., f64::max))
    };
    let agrees =
        |volume: f64, moment: [f64; 3], wanted: (f64, [f64; 3]), slack: f64, reach: f64| {
            (volume - wanted.0).abs() <= slack
                && (0..3).all(|i| (moment[i] - wanted.1[i]).abs() <= slack * reach)
        };

    // First check the new solid alone against the prediction.
    let (mut next, mut patch) =
        candidate(doc, id, name, definition(ExtrudeOperation::NewBody, None))?;
    let mut after = regenerated(&next, kernel)?;
    let mut output = body(&after, id).ok_or_else(missing)?;
    let (own_volume, own_moment) = moments(kernel, &output)?;
    let own_reach = reach(&output)?;
    let own_slack = request
        .predicted
        .iter()
        .find(|p| {
            agrees(
                own_volume,
                own_moment,
                (p.volume, p.moment),
                p.slack,
                own_reach,
            )
        })
        .map(|p| p.slack)
        .ok_or_else(|| {
            invalid("the kernel's solid differs from the one these sketches describe")
        })?;

    // Then compare the combined body with the overlap, measured on its own.
    let (mut volume, mut changed_volume) = (own_volume, own_volume);
    if request.mode != LoftMode::NewBody {
        let (target_id, target) =
            crate::edge_creation::current_body(doc, model).ok_or_else(missing)?;
        let (target_volume, target_moment) = moments(kernel, &target)?;
        // Bodies that only touch have no common solid; the comparison below
        // refuses if a real overlap was missed.
        let (overlap, overlap_moment) = kernel
            .boolean(target, output.clone(), BooleanOp::Intersect)
            .and_then(|common| moments(kernel, &common))
            .unwrap_or((0., [0.; 3]));
        let slack = own_slack + target_volume * TARGET_TOLERANCE;
        let (operation, sign) = match request.mode {
            LoftMode::Cut => (ExtrudeOperation::Cut, -1.),
            _ => (ExtrudeOperation::Join, 1.),
        };
        let (wanted_change, wanted_moment): (f64, [f64; 3]) = match request.mode {
            LoftMode::Cut => (overlap, overlap_moment),
            _ => (
                own_volume - overlap,
                std::array::from_fn(|i| own_moment[i] - overlap_moment[i]),
            ),
        };
        if wanted_change <= slack {
            return Err(invalid(&format!("the {noun} would not change the body")));
        }
        (next, patch) = candidate(doc, id, name, definition(operation, Some(target_id)))?;
        after = regenerated(&next, kernel).map_err(|error| {
            invalid(&format!(
                "the result is not one solid; the {noun} must touch the body and must not split it ({error})"
            ))
        })?;
        output = body(&after, id).ok_or_else(missing)?;
        let moment;
        (volume, moment) = moments(kernel, &output)?;
        let wanted = (
            target_volume + sign * wanted_change,
            std::array::from_fn(|i| target_moment[i] + sign * wanted_moment[i]),
        );
        if !agrees(
            volume,
            moment,
            wanted,
            slack,
            reach(&output)?.max(own_reach),
        ) {
            return Err(invalid("the combined body differs from its parts"));
        }
        changed_volume = wanted_change;
    }
    let evidence = verify_editor_document(&next, kernel)?;
    let mesh = kernel.tessellate(&output, &opencad_geometry::TessellationSettings::default())?;
    opencad_feature::seated_standard_hole::validate_owned_hole_mesh(&mesh)
        .map_err(|_| invalid("the result has no closed display mesh"))?;
    Ok(VerifiedSolid {
        own_volume,
        changed_volume,
        volume,
        patch,
        evidence,
    })
}
