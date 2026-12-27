//! Material difference between two part files (ADR-115).

use opencad_core::{OpenCadError, Result};
use opencad_desktop::material_diff::MaterialDiff;
use opencad_file::{read_ocad, OcadDocument};
use serde::{Deserialize, Serialize};

/// Volumes of the compared material, cubic millimetres.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MaterialDiffSummary {
    /// The base document the preview was compared to.
    pub base: String,
    pub unchanged_mm3: f64,
    pub added_mm3: f64,
    pub removed_mm3: f64,
}

/// Compare the part at `path` with the part at `base`.
pub(crate) fn material_diff(base: &str, path: &str) -> Result<(MaterialDiff, MaterialDiffSummary)> {
    let diff = opencad_desktop::material_diff::material_diff(&read_part(base)?, &read_part(path)?)?;
    let summary = MaterialDiffSummary {
        base: base.to_string(),
        unchanged_mm3: diff.unchanged_mm3,
        added_mm3: diff.added_mm3,
        removed_mm3: diff.removed_mm3,
    };
    Ok((diff, summary))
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
