//! The part on disk beside one of its versions in Git (ADR-152). Read-only.

use crate::git_versions::document_at_version;
use crate::material_diff::{material_diff, MaterialDiff};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use opencad_core::{DocumentKind, OpenCadError, Result};
use opencad_file::{diff_documents, read_ocad, OcadDocument};
use opencad_graph::SemanticChange;
use opencad_render::{
    encode_png, render_preview_styled, PreviewFraming, PreviewMesh, PreviewStyle, PreviewView,
};
use serde::Serialize;

const WIDTH: u32 = 960;
const HEIGHT: u32 = 540;
const VIEWS: [PreviewView; 4] = [
    PreviewView::Iso,
    PreviewView::Front,
    PreviewView::Top,
    PreviewView::Right,
];

/// One direction, as PNG images with the same framing.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ComparisonView {
    pub view: String,
    /// Unchanged material grey, added green, removed red.
    pub png_base64: String,
    /// Without the unchanged material, which can hide a change. Absent when
    /// nothing changed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub changes_png_base64: Option<String>,
}

/// What changed from a version in Git to the document on disk.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct VersionComparison {
    pub document_id: String,
    pub revision: String,
    pub unchanged_mm3: f64,
    pub added_mm3: f64,
    pub removed_mm3: f64,
    pub views: Vec<ComparisonView>,
    /// Changed parameters and features, in words.
    pub changes: Vec<String>,
    /// Further differences in the design that `changes` does not describe.
    pub other_changes: usize,
}

/// Compare the part at `path` with its version in the commit `revision`.
pub fn compare_document_version(path: &str, revision: &str) -> Result<VersionComparison> {
    let after = read_ocad(path)?;
    if after.metadata.kind != DocumentKind::Part {
        return Err(OpenCadError::validation("only parts can be compared"));
    }
    let before = document_at_version(path, revision)?;
    if before.metadata.kind != DocumentKind::Part {
        return Err(OpenCadError::validation("that version is not a part"));
    }
    compare_documents(&before, &after, revision)
}

fn compare_documents(
    before: &OcadDocument,
    after: &OcadDocument,
    revision: &str,
) -> Result<VersionComparison> {
    let diff = material_diff(before, after)?;
    let views = comparison_views(&diff)?;
    let (changes, other_changes) = described_changes(before, after);
    Ok(VersionComparison {
        document_id: after.metadata.id.as_str().into(),
        revision: revision.into(),
        unchanged_mm3: diff.unchanged_mm3,
        added_mm3: diff.added_mm3,
        removed_mm3: diff.removed_mm3,
        views,
        changes,
        other_changes,
    })
}

/// The four views of a comparison.
pub(crate) fn comparison_views(diff: &MaterialDiff) -> Result<Vec<ComparisonView>> {
    let objects = diff.objects();
    let meshes = |skip: &str| -> Vec<PreviewMesh<'_>> {
        objects
            .iter()
            .filter(|(name, ..)| *name != skip)
            .map(|(_, mesh, color)| PreviewMesh {
                mesh,
                color: *color,
            })
            .collect()
    };
    let (all, changed) = (meshes(""), meshes("unchanged"));
    let drawn = &|view: PreviewView| -> Result<ComparisonView> {
        let mut framing = PreviewFraming::new(view).with_shadow(false);
        framing.include(&all);
        let picture = |meshes: &[PreviewMesh<'_>]| -> Result<String> {
            let image =
                render_preview_styled(meshes, &framing, WIDTH, HEIGHT, &PreviewStyle::PLAIN)?;
            Ok(STANDARD.encode(encode_png(image.width, image.height, &image.rgba)?))
        };
        Ok(ComparisonView {
            view: view.name().into(),
            png_base64: picture(&all)?,
            changes_png_base64: if changed.is_empty() {
                None
            } else {
                Some(picture(&changed)?)
            },
        })
    };
    // Each view is drawn from the same meshes, on a thread of its own.
    std::thread::scope(|scope| {
        VIEWS
            .map(|view| scope.spawn(move || drawn(view)))
            .into_iter()
            .map(|thread| {
                thread
                    .join()
                    .unwrap_or_else(|_| Err(OpenCadError::Other("drawing a view failed".into())))
            })
            .collect::<Result<Vec<_>>>()
    })
}

/// Parameters and features that differ, by name, and the number of others.
pub(crate) fn described_changes(
    before: &OcadDocument,
    after: &OcadDocument,
) -> (Vec<String>, usize) {
    let feature = |id: &str| {
        [after, before]
            .iter()
            .flat_map(|doc| &doc.feature_nodes)
            .find(|node| node.id == id)
            .map_or_else(|| id.to_string(), |node| node.name.clone())
    };
    let parameter = |id: &str| {
        [after, before]
            .iter()
            .find_map(|doc| doc.parameters.get(id))
            .map_or_else(|| id.to_string(), |entry| entry.name.clone())
    };
    let (mut words, mut others) = (Vec::new(), 0);
    for change in diff_documents(before, after).changes {
        words.push(match &change {
            SemanticChange::ParameterChanged { id, before, after } => {
                format!("{}: {before} → {after}", parameter(id))
            }
            SemanticChange::FeatureAdded { id, feature_type } => {
                format!("Added {feature_type} “{}”", feature(id))
            }
            SemanticChange::FeatureRemoved { id } => format!("Removed “{}”", feature(id)),
            SemanticChange::FeatureMoved { id, .. } => {
                format!("Moved “{}” in the feature tree", feature(id))
            }
            SemanticChange::FeatureModified {
                id,
                field,
                before,
                after,
            } => format!("{} {field}: {before} → {after}", feature(id)),
            _ => {
                others += 1;
                continue;
            }
        });
    }
    (words, others)
}
