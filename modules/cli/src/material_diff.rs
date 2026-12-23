//! Material difference between two versions of a part (ADR-115).
//!
//! Both documents are regenerated in one kernel and compared with exact solid
//! booleans, so the result is the material itself, not a mesh or pixel diff.

use opencad_core::{OpenCadError, Result};
use opencad_file::{read_ocad, OcadDocument};
use opencad_geometry::MeshSet;
#[cfg(feature = "occt")]
use opencad_geometry::{BooleanOp, GeometryKernel, KernelBody, TessellationSettings};
use serde::{Deserialize, Serialize};

/// Largest accepted volume imbalance, relative to the larger of the two parts.
/// The booleans must account for both parts within it, or the comparison is
/// refused rather than drawn wrong.
#[cfg(feature = "occt")]
const VOLUME_BALANCE_TOLERANCE: f64 = 1e-6;

/// Volumes of the compared material, cubic millimetres.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MaterialDiffSummary {
    /// The base document the preview was compared to.
    pub base: String,
    pub unchanged_mm3: f64,
    pub added_mm3: f64,
    pub removed_mm3: f64,
}

/// Unchanged, added and removed material, in model coordinates.
pub(crate) struct MaterialDiff {
    pub unchanged: MeshSet,
    pub added: MeshSet,
    pub removed: MeshSet,
    pub summary: MaterialDiffSummary,
}

/// Compare the part at `path` with the part at `base`.
pub(crate) fn material_diff(base: &str, path: &str) -> Result<MaterialDiff> {
    let (before, after) = (read_part(base)?, read_part(path)?);
    #[cfg(feature = "occt")]
    {
        let kernel = opencad_kernel_occt::OcctGeometryKernel::new();
        let before = regenerate(&kernel, before)?;
        let after = regenerate(&kernel, after)?;
        compare_bodies(&kernel, base, &before, &after)
    }
    #[cfg(not(feature = "occt"))]
    {
        let _ = (before, after);
        Err(OpenCadError::Other(
            "OCCT backend disabled; rebuild with --features occt".into(),
        ))
    }
}

fn read_part(path: &str) -> Result<OcadDocument> {
    let doc = read_ocad(path)?;
    if doc.drawing.is_some() || doc.assembly.is_some() {
        return Err(OpenCadError::validation(format!(
            "material comparison needs two parts; '{path}' is not a part"
        )));
    }
    Ok(doc)
}

#[cfg(feature = "occt")]
fn regenerate<K: GeometryKernel>(kernel: &K, doc: OcadDocument) -> Result<KernelBody> {
    let parameters = doc.parameters.clone();
    let semantic_refs = doc.semantic_refs.clone();
    let mut model = doc.into_part_model();
    model.regenerate(
        kernel,
        &opencad_feature::FeatureRegistry::with_defaults(),
        Some(&parameters),
        Some(&semantic_refs),
    )?;
    model
        .active_body()
        .cloned()
        .ok_or_else(|| OpenCadError::validation("document has no solid body to compare"))
}

#[cfg(feature = "occt")]
fn compare_bodies(
    kernel: &dyn GeometryKernel,
    base: &str,
    before: &KernelBody,
    after: &KernelBody,
) -> Result<MaterialDiff> {
    let volume =
        |body: &KernelBody| -> Result<f64> { Ok(kernel.mass_properties(body, 1.0)?.volume_m3) };
    let material = |lhs: &KernelBody, rhs: &KernelBody, op| -> Result<(MeshSet, f64)> {
        let mut meshes = Vec::new();
        let mut total_m3 = 0.0;
        for piece in kernel.boolean_pieces(lhs, rhs, op)? {
            total_m3 += volume(&piece)?;
            meshes.push(kernel.tessellate(&piece, &TessellationSettings::default())?);
        }
        Ok((MeshSet::merge(&meshes), total_m3))
    };
    let (unchanged, unchanged_m3) = material(after, before, BooleanOp::Intersect)?;
    let (added, added_m3) = material(after, before, BooleanOp::Subtract)?;
    let (removed, removed_m3) = material(before, after, BooleanOp::Subtract)?;

    let (before_m3, after_m3) = (volume(before)?, volume(after)?);
    let allowed_m3 = VOLUME_BALANCE_TOLERANCE * before_m3.max(after_m3);
    let balanced = (unchanged_m3 + added_m3 - after_m3).abs() <= allowed_m3
        && (unchanged_m3 + removed_m3 - before_m3).abs() <= allowed_m3;
    if !balanced {
        return Err(OpenCadError::validation(format!(
            "material comparison does not balance: unchanged {:.3} mm³ + added {:.3} mm³ vs {:.3} mm³ after, + removed {:.3} mm³ vs {:.3} mm³ before",
            unchanged_m3 * 1e9,
            added_m3 * 1e9,
            after_m3 * 1e9,
            removed_m3 * 1e9,
            before_m3 * 1e9,
        )));
    }
    let round = |volume_m3: f64| (volume_m3 * 1e12).round() / 1e3;
    Ok(MaterialDiff {
        unchanged,
        added,
        removed,
        summary: MaterialDiffSummary {
            base: base.to_string(),
            unchanged_mm3: round(unchanged_m3),
            added_mm3: round(added_m3),
            removed_mm3: round(removed_m3),
        },
    })
}
