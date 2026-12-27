//! `musubicad regen` command (Task-123+).

use std::path::Path;

use opencad_ai::{
    assembly_assertion_context, evaluate_assertions, motion_interference_evidence,
    required_assertions_pass, AssertionContext, AssertionResult,
};
use opencad_assembly::{
    detect_interferences_with_tolerance, ChildPart, InstanceRegenStatus, ResolvedChild,
};
use opencad_core::{Assertion, AssertionSeverity, DocumentKind, OpenCadError};
use opencad_feature::{FeatureRegistry, PartModel, RegenReport, RegenerationTrace};
use opencad_file::{read_ocad, write_expanded_dir, OcadDocument};
use opencad_geometry::{GeometryKernel, ReferenceProvenance, ReferenceStatus};
use opencad_graph::{evaluate_param_graph, FeatureGraph, ParamGraph};
use opencad_sketch::Sketch;
use serde::{Deserialize, Serialize};

#[cfg(feature = "occt")]
use opencad_kernel_occt::OcctGeometryKernel;

use opencad_core::Result;

pub(crate) const DEFAULT_DENSITY_KG_PER_M3: f64 = opencad_desktop::DEFAULT_DENSITY_KG_PER_M3;

pub use opencad_desktop::{inspect_document_regeneration, RegenInspectionResult};

/// Summary printed by `musubicad regen`.
#[derive(Debug, Clone, PartialEq)]
pub struct RegenSummary {
    pub assembly_leaves: Vec<AssemblyLeafResult>,
    pub kernel: String,
    pub report: RegenReport,
    pub volume_m3: Option<f64>,
    pub mass_kg: Option<f64>,
    pub instances: Option<usize>,
    pub mate_dof: Option<i32>,
    pub mate_max_error: Option<f64>,
    /// Executable design assertion results (MCAD-P6-004); empty when the
    /// document declares no assertions.
    pub assertions: Vec<AssertionResult>,
    pub drawing_dimensions: Vec<crate::drawing::DrawingDimensionResult>,
    pub drawing_angular_dimensions: Vec<crate::drawing::DrawingAngularDimensionResult>,
    pub drawing_radial_dimensions: Vec<crate::drawing::DrawingRadialDimensionResult>,
    pub drawing_sections: Vec<crate::drawing::DrawingSectionResult>,
    pub drawing_details: Vec<crate::drawing::DrawingDetailResult>,
    /// Findings of parts that do not stop regeneration (MCAD-P17-055).
    pub warnings: Vec<opencad_core::ValidationMessage>,
}

/// Serializable regeneration result for Agent API responses.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RegenResult {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub assembly_leaves: Vec<AssemblyLeafResult>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_dof: Option<i32>,
    pub kernel: String,
    pub regenerated: Vec<String>,
    pub skipped_suppressed: Vec<String>,
    pub volume_m3: Option<f64>,
    pub mass_kg: Option<f64>,
    pub density_kg_per_m3: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub instances: Option<usize>,
    pub trace: RegenerationTrace,
    /// Fail-closed semantic reference provenance (MCAD-P6-003).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reference_provenance: Vec<ReferenceProvenance>,
    /// Executable design assertion results (MCAD-P6-004).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub assertions: Vec<AssertionResult>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub drawing_dimensions: Vec<crate::drawing::DrawingDimensionResult>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub drawing_angular_dimensions: Vec<crate::drawing::DrawingAngularDimensionResult>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub drawing_radial_dimensions: Vec<crate::drawing::DrawingRadialDimensionResult>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub drawing_sections: Vec<crate::drawing::DrawingSectionResult>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub drawing_details: Vec<crate::drawing::DrawingDetailResult>,
    /// Findings of parts that do not stop regeneration, such as a cut that
    /// misses its body (MCAD-P17-055).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<opencad_core::ValidationMessage>,
}

/// Design body required for in-memory regeneration.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
pub struct RegenBodyParams {
    pub parameters: ParamGraph,
    pub sketches: Vec<Sketch>,
    pub feature_graph: FeatureGraph,
    pub feature_nodes: Vec<opencad_feature::FeatureNode>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AssemblyLeafResult {
    pub instance_path: Vec<String>,
    pub source_doc: String,
    pub source_revision: String,
    pub placement: opencad_geometry::RigidTransform,
    pub bounds_size_m: [f64; 3],
    pub volume_m3: f64,
}

impl From<RegenSummary> for RegenResult {
    fn from(summary: RegenSummary) -> Self {
        let report = summary.report;
        Self {
            context_dof: if summary.assembly_leaves.is_empty() {
                None
            } else {
                summary.mate_dof
            },
            assembly_leaves: summary.assembly_leaves,
            kernel: summary.kernel,
            regenerated: report.regenerated,
            skipped_suppressed: report.skipped_suppressed,
            volume_m3: summary.volume_m3,
            mass_kg: summary.mass_kg,
            density_kg_per_m3: DEFAULT_DENSITY_KG_PER_M3,
            instances: summary.instances,
            trace: report.trace,
            reference_provenance: report.reference_provenance,
            assertions: summary.assertions,
            drawing_dimensions: summary.drawing_dimensions,
            drawing_angular_dimensions: summary.drawing_angular_dimensions,
            drawing_radial_dimensions: summary.drawing_radial_dimensions,
            drawing_sections: summary.drawing_sections,
            drawing_details: summary.drawing_details,
            warnings: summary.warnings,
        }
    }
}

pub fn regen_document(path: &str, sync_topo_refs: bool) -> Result<RegenSummary> {
    if sync_topo_refs {
        let mut doc = read_ocad(path)?;
        if doc.assembly.as_ref().is_some_and(|m| m.has_articulations()) {
            return Err(OpenCadError::validation(
                "articulated assembly topo-ref sync is unsupported; use DesignPatch",
            ));
        }
        let summary = regen_ocad_document(path, &doc)?;
        crate::topo_sync::sync_document_topo_refs(&mut doc)?;
        write_expanded_dir(path, &doc)?;
        return Ok(summary);
    }
    let doc = read_ocad(path)?;
    regen_ocad_document(path, &doc)
}

pub fn regen_ocad_document(path: &str, doc: &OcadDocument) -> Result<RegenSummary> {
    if doc.drawing.is_some() {
        let drawing = crate::drawing::regenerate_drawing(path, doc)?;
        let regenerated: Vec<String> = drawing
            .sheets
            .iter()
            .flat_map(|(sheet, _)| sheet.views.iter().map(|view| view.id.as_str().to_string()))
            .collect();
        let reference_provenance = drawing
            .dimensions
            .iter()
            .filter_map(|d| d.reference_provenance.clone())
            .collect();
        return Ok(RegenSummary {
            assembly_leaves: Vec::new(),
            kernel: "OCCT 8.0.0 (cadrum static)".into(),
            report: RegenReport {
                regenerated: regenerated.clone(),
                reference_provenance,
                trace: RegenerationTrace::observed(
                    regenerated,
                    Vec::new(),
                    0,
                    0,
                    0,
                    Default::default(),
                ),
                ..Default::default()
            },
            volume_m3: None,
            mass_kg: None,
            instances: None,
            mate_dof: None,
            mate_max_error: None,
            assertions: Vec::new(),
            drawing_dimensions: drawing.dimensions,
            drawing_angular_dimensions: drawing.angular_dimensions,
            drawing_radial_dimensions: drawing.radial_dimensions,
            drawing_sections: drawing.sections,
            drawing_details: drawing.details,
            warnings: Vec::new(),
        });
    }
    if let Some(assembly) = &doc.assembly {
        return regen_assembly_document(path, doc, assembly);
    }

    let parameters = doc.parameters.clone();
    let assertions = doc.assertions.clone();
    let mut model = doc.clone().into_part_model();
    let mut summary = regenerate_part(&mut model, Some(&parameters), Some(&doc.semantic_refs))?;
    if !assertions.is_empty() {
        summary.assertions = evaluate_part_assertions(
            &part_kernel(),
            &model,
            &parameters,
            &summary.report,
            &assertions,
        );
        if !required_assertions_pass(&summary.assertions) {
            return Err(assertion_violation(
                "regeneration violated a required document assertion",
                &summary.assertions,
            ));
        }
    }
    Ok(summary)
}

/// A validation error that names every failed required assertion and why.
pub(crate) fn assertion_violation(prefix: &str, results: &[AssertionResult]) -> OpenCadError {
    let failed = results
        .iter()
        .filter(|result| result.severity == AssertionSeverity::Required && !result.passed)
        .map(|result| format!("{} ({})", result.id, result.message))
        .collect::<Vec<_>>();
    OpenCadError::validation(format!("{prefix}: {}", failed.join("; ")))
}

#[cfg(feature = "occt")]
fn part_kernel() -> OcctGeometryKernel {
    OcctGeometryKernel::new()
}

#[cfg(not(feature = "occt"))]
fn part_kernel() -> opencad_geometry::MockGeometryKernel {
    opencad_geometry::MockGeometryKernel::new()
}

/// Evaluate part document assertions against regenerated evidence.
fn evaluate_part_assertions(
    kernel: &impl GeometryKernel,
    model: &PartModel,
    parameters: &ParamGraph,
    report: &RegenReport,
    assertions: &[Assertion],
) -> Vec<AssertionResult> {
    let parameter_values = evaluate_param_graph(parameters)
        .unwrap_or_default()
        .into_iter()
        .collect();
    let body = model.active_body();
    let mass_kg = body
        .and_then(|body| kernel.mass_properties(body, DEFAULT_DENSITY_KG_PER_M3).ok())
        .map(|mass| mass.mass_kg);
    let bounding_box_size_m = body
        .and_then(|body| kernel.bounding_box(body).ok())
        .map(|bounds| {
            [
                bounds.max[0] - bounds.min[0],
                bounds.max[1] - bounds.min[1],
                bounds.max[2] - bounds.min[2],
            ]
        });
    let context = AssertionContext {
        parameter_values,
        mass_kg,
        bounding_box_size_m,
        body_count: Some(1),
        reference_provenance: report.reference_provenance.clone(),
        assembly_dof: None,
        interference_count: None,
        motion_interference: Default::default(),
    };
    evaluate_assertions(assertions, &context)
}

pub fn regen_body(body: &RegenBodyParams) -> Result<RegenSummary> {
    let mut model = PartModel::new();
    model.graph = body.feature_graph.clone();
    for sketch in &body.sketches {
        model
            .sketches
            .insert(sketch.id.as_str().to_string(), sketch.clone());
    }
    for node in &body.feature_nodes {
        model.nodes.insert(node.id.clone(), node.clone());
    }
    regenerate_part(&mut model, Some(&body.parameters), None)
}

fn regen_assembly_document(
    path: &str,
    doc: &OcadDocument,
    assembly: &opencad_assembly::AssemblyModel,
) -> Result<RegenSummary> {
    #[cfg(feature = "occt")]
    {
        let kernel = OcctGeometryKernel::new();
        let kernel_name = OcctGeometryKernel::occt_version().to_string();
        regen_assembly_with_kernel(path, doc, assembly, &kernel, kernel_name)
    }

    #[cfg(not(feature = "occt"))]
    {
        let kernel = opencad_geometry::MockGeometryKernel::new();
        regen_assembly_with_kernel(path, doc, assembly, &kernel, "MockGeometryKernel".into())
    }
}

/// Regenerate an assembly and evaluate its design assertions (MCAD-P10-001).
///
/// Interference is only computed when the document declares assertions, so
/// a plain `regen` keeps its cost.
fn regen_assembly_with_kernel(
    path: &str,
    doc: &OcadDocument,
    assembly: &opencad_assembly::AssemblyModel,
    kernel: &impl GeometryKernel,
    kernel_name: String,
) -> Result<RegenSummary> {
    let registry = FeatureRegistry::with_defaults();
    let assembly_root = assembly_root(path);
    let libraries = project_libraries(&assembly_root)?;
    let report = opencad_assembly::regenerate_assembly_with_libraries(
        assembly,
        &doc.metadata.id,
        &assembly_root,
        kernel,
        &registry,
        &mut load_child_document,
        libraries.as_ref(),
    )?;
    let mut assembly_leaves = Vec::new();
    if report.scene.articulated {
        for leaf in &report.scene.leaves {
            let bounds = kernel.bounding_box(&leaf.body)?;
            assembly_leaves.push(AssemblyLeafResult {
                instance_path: leaf
                    .instance_path
                    .iter()
                    .map(|id| id.as_str().to_owned())
                    .collect(),
                source_doc: leaf.source_doc.as_str().to_owned(),
                source_revision: leaf.source_revision.clone(),
                placement: leaf.placement,
                bounds_size_m: bounds.size(),
                volume_m3: kernel
                    .mass_properties(&leaf.body, DEFAULT_DENSITY_KG_PER_M3)?
                    .volume_m3,
            });
        }
        assembly_leaves.sort_by(|a, b| a.instance_path.cmp(&b.instance_path));
    }
    let assertions = if doc.assertions.is_empty() {
        Vec::new()
    } else {
        let interference_count =
            detect_interferences_with_tolerance(kernel, &report.scene, Default::default())?.len();
        let mut context = assembly_assertion_context(&doc.parameters, &report, interference_count);
        context.motion_interference =
            motion_interference_evidence(kernel, assembly, &report.scene, &doc.assertions);
        let results = evaluate_assertions(&doc.assertions, &context);
        if !required_assertions_pass(&results) {
            return Err(assertion_violation(
                "regeneration violated a required document assertion",
                &results,
            ));
        }
        results
    };
    let (volume_m3, mass_kg) = report
        .scene
        .mass
        .map(|mass| (Some(mass.volume_m3), Some(mass.mass_kg)))
        .unwrap_or((None, None));
    Ok(RegenSummary {
        assembly_leaves,
        kernel: kernel_name,
        report: assembly_regen_report(&report),
        volume_m3,
        mass_kg,
        instances: Some(report.instance_count),
        mate_dof: if report.scene.articulated {
            report.scene.context_dof
        } else {
            report.mate_solve.as_ref().map(|solve| solve.dof)
        },
        mate_max_error: report.mate_solve.as_ref().map(|solve| solve.max_error),
        assertions,
        drawing_dimensions: Vec::new(),
        drawing_angular_dimensions: Vec::new(),
        drawing_radial_dimensions: Vec::new(),
        drawing_sections: Vec::new(),
        drawing_details: Vec::new(),
        warnings: opencad_desktop::library_insert::assembly_part_warnings(&report).messages(),
    })
}

fn assembly_regen_report(report: &opencad_assembly::AssemblyRegenReport) -> RegenReport {
    let regenerated: Vec<String> = report
        .instances
        .iter()
        .filter(|instance| matches!(instance.status, InstanceRegenStatus::Ok))
        .map(|instance| instance.instance_id.as_str().to_string())
        .collect();
    let trace =
        RegenerationTrace::observed(regenerated.clone(), Vec::new(), 0, 0, 0, Default::default());
    RegenReport {
        regenerated,
        skipped_suppressed: Vec::new(),
        cached_nodes: Vec::new(),
        face_history: Vec::new(),
        trace,
        reference_provenance: Vec::new(),
    }
}

/// The project library table of an assembly (ADR-113). The project root is
/// the assembly document's own root; nothing searches parent directories.
/// Without a table, library components fail per instance with a clear error.
pub(crate) fn project_libraries(
    assembly_root: &Path,
) -> Result<Option<opencad_assembly::LibraryResolver>> {
    opencad_assembly::LibraryResolver::load_if_present(assembly_root)
}

pub(crate) fn assembly_root(path: &str) -> std::path::PathBuf {
    let path = Path::new(path);
    if path.extension().and_then(|ext| ext.to_str()) == Some("ocad") {
        path.parent()
            .map(|parent| parent.to_path_buf())
            .unwrap_or_else(|| Path::new(".").to_path_buf())
    } else {
        path.to_path_buf()
    }
}

fn load_child_document(path: &Path) -> Result<ResolvedChild> {
    let doc = read_ocad(path)?;
    let revision = opencad_ai::design_state_revision(&opencad_file::document_design_state(&doc))?;
    match doc.metadata.kind {
        DocumentKind::Assembly => {
            let assembly = doc.assembly.ok_or_else(|| {
                opencad_core::OpenCadError::validation(format!(
                    "assembly document '{}' is missing assembly model",
                    path.display()
                ))
            })?;
            Ok(ResolvedChild::Assembly {
                model: Box::new(assembly),
                doc_id: doc.metadata.id,
            })
        }
        DocumentKind::Part => {
            let doc_id = doc.metadata.id.clone();
            let parameters = doc.parameters.clone();
            let semantic_refs = doc.semantic_refs.clone();
            let part = doc.into_part_model();
            Ok(ResolvedChild::Part(Box::new(ChildPart {
                doc_id,
                parameters,
                part,
                semantic_refs,
            })))
        }
        DocumentKind::Drawing => Err(opencad_core::OpenCadError::validation(format!(
            "child document '{}' has drawing kind; expected part or assembly",
            path.display()
        ))),
    }
    .map(|child| child.with_revision(revision))
}

pub fn regenerate_part(
    model: &mut PartModel,
    parameters: Option<&ParamGraph>,
    semantic_refs: Option<&[opencad_geometry::TopoRef]>,
) -> Result<RegenSummary> {
    let registry = FeatureRegistry::with_defaults();

    #[cfg(feature = "occt")]
    {
        let kernel = OcctGeometryKernel::new();
        let kernel_name = OcctGeometryKernel::occt_version().to_string();
        let report = model.regenerate(&kernel, &registry, parameters, semantic_refs)?;
        let (volume_m3, mass_kg) = mass_for_active_body(model, &kernel);
        let warnings = model.idle_cut_warnings(&kernel, semantic_refs.unwrap_or(&[]))?;
        Ok(RegenSummary {
            assembly_leaves: Vec::new(),
            kernel: kernel_name,
            report,
            volume_m3,
            mass_kg,
            instances: None,
            mate_dof: None,
            mate_max_error: None,
            assertions: Vec::new(),
            drawing_dimensions: Vec::new(),
            drawing_angular_dimensions: Vec::new(),
            drawing_radial_dimensions: Vec::new(),
            drawing_sections: Vec::new(),
            drawing_details: Vec::new(),
            warnings,
        })
    }

    #[cfg(not(feature = "occt"))]
    {
        let kernel = opencad_geometry::MockGeometryKernel::new();
        let report = model.regenerate(&kernel, &registry, parameters, semantic_refs)?;
        let (volume_m3, mass_kg) = mass_for_active_body(model, &kernel);
        Ok(RegenSummary {
            assembly_leaves: Vec::new(),
            kernel: "MockGeometryKernel".into(),
            report,
            volume_m3,
            mass_kg,
            instances: None,
            mate_dof: None,
            mate_max_error: None,
            assertions: Vec::new(),
            drawing_dimensions: Vec::new(),
            drawing_angular_dimensions: Vec::new(),
            drawing_radial_dimensions: Vec::new(),
            drawing_sections: Vec::new(),
            drawing_details: Vec::new(),
            warnings: Vec::new(),
        })
    }
}

fn mass_for_active_body<K: GeometryKernel>(
    model: &PartModel,
    kernel: &K,
) -> (Option<f64>, Option<f64>) {
    let Some(body) = model.active_body() else {
        return (None, None);
    };
    let Ok(mass) = kernel.mass_properties(body, DEFAULT_DENSITY_KG_PER_M3) else {
        return (None, None);
    };
    (Some(mass.volume_m3), Some(mass.mass_kg))
}

pub fn print_summary(summary: &RegenSummary) {
    crate::patch::print_warnings(&summary.warnings);
    println!("kernel: {}", summary.kernel);
    for detail in &summary.drawing_details {
        println!(
            "detail: {} parent: {} magnification: {} scale: {} segments: {}",
            detail.view_id,
            detail.parent_view_id,
            detail.magnification,
            detail.scale,
            detail.segment_count
        );
    }
    for section in &summary.drawing_sections {
        println!(
            "section: {} area_m2: {} loops: {} edges: {}",
            section.view_id, section.area_m2, section.loop_count, section.edge_count
        );
    }
    for d in &summary.drawing_radial_dimensions {
        println!(
            "dimension: {} measured_radial_length_m: {} radius_m: {}",
            d.dimension_id, d.measured_length_m, d.radius_m
        );
    }
    for dimension in &summary.drawing_angular_dimensions {
        println!(
            "dimension: {} measured_angle_rad: {}",
            dimension.dimension_id, dimension.measured_angle_rad
        );
    }
    for dimension in &summary.drawing_dimensions {
        println!(
            "dimension: {} measured_length_m: {}",
            dimension.dimension_id, dimension.measured_length_m
        );
    }
    if let Some(instances) = summary.instances {
        println!("instances: {instances}");
    }
    println!("regenerated: {} features", summary.report.regenerated.len());
    for id in &summary.report.regenerated {
        println!("  {id}");
    }
    if !summary.report.cached_nodes.is_empty() {
        println!(
            "cached: {} features (unchanged inputs, no kernel work)",
            summary.report.cached_nodes.len()
        );
    }
    println!(
        "trace: solver_calls={} kernel_calls={} elapsed_time_ms={} hash={}",
        summary.report.trace.solver_call_count,
        summary.report.trace.geometry_kernel_call_count,
        summary.report.trace.elapsed_time_ms,
        summary.report.trace.trace_hash_sha256
    );
    if !summary.report.skipped_suppressed.is_empty() {
        println!("suppressed: {}", summary.report.skipped_suppressed.len());
        for id in &summary.report.skipped_suppressed {
            println!("  {id}");
        }
    }
    if let Some(volume) = summary.volume_m3 {
        println!("volume_m3: {volume}");
    }
    if let Some(mass) = summary.mass_kg {
        println!("mass_kg: {mass} (density {DEFAULT_DENSITY_KG_PER_M3} kg/m^3)");
    }
    if let Some(dof) = summary.mate_dof {
        println!("mate_dof: {dof}");
    }
    if let Some(error) = summary.mate_max_error {
        println!("mate_max_error: {error}");
    }
    if !summary.report.reference_provenance.is_empty() {
        let count = |status: ReferenceStatus| {
            summary
                .report
                .reference_provenance
                .iter()
                .filter(|provenance| provenance.status == status)
                .count()
        };
        println!(
            "references: exact={} derived={} fingerprint={} ambiguous={} missing={} consumed={}",
            count(ReferenceStatus::Exact),
            count(ReferenceStatus::Derived),
            count(ReferenceStatus::Fingerprint),
            count(ReferenceStatus::Ambiguous),
            count(ReferenceStatus::Missing),
            count(ReferenceStatus::Consumed)
        );
        for provenance in &summary.report.reference_provenance {
            println!(
                "  {} {:?} {}",
                provenance.ref_id, provenance.status, provenance.reason
            );
        }
    }
    if !summary.assertions.is_empty() {
        for result in &summary.assertions {
            println!(
                "assertion {}: {} ({})",
                result.id,
                if result.passed { "PASS" } else { "FAIL" },
                result.message
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use opencad_core::{DocumentId, DocumentMetadata};
    use opencad_desktop::RegenInspectionStatus;
    use opencad_feature::bracket_with_hole;
    use opencad_file::{write_expanded_dir, OcadDocument};
    use opencad_graph::bracket_parameters;
    use tempfile::tempdir;

    #[test]
    fn regen_bracket_fixture() {
        let part = bracket_with_hole().expect("model");
        let metadata = DocumentMetadata::new(
            DocumentId::new("doc:bracket_001").expect("id"),
            "Bracket with Mounting Hole",
        );
        let mut doc = OcadDocument::from_part_model(metadata, &part);
        doc.parameters = bracket_parameters();
        let dir = tempdir().expect("tempdir");
        write_expanded_dir(dir.path(), &doc).expect("write");

        let summary = regen_document(dir.path().to_str().expect("path"), false).expect("regen");
        assert_eq!(summary.report.regenerated.len(), 4);
        assert!(summary.volume_m3.unwrap_or(0.0) > 0.0);
    }

    fn write_bracket(part: &PartModel) -> tempfile::TempDir {
        let metadata = DocumentMetadata::new(
            DocumentId::new("doc:bracket_001").expect("id"),
            "Bracket with Mounting Hole",
        );
        let mut doc = OcadDocument::from_part_model(metadata, part);
        doc.parameters = bracket_parameters();
        let dir = tempdir().expect("tempdir");
        write_expanded_dir(dir.path(), &doc).expect("write");
        dir
    }

    fn file_bytes(dir: &Path) -> Vec<(std::path::PathBuf, Vec<u8>)> {
        let mut files = Vec::new();
        let mut pending = vec![dir.to_path_buf()];
        while let Some(path) = pending.pop() {
            for entry in std::fs::read_dir(&path).expect("dir") {
                let path = entry.expect("entry").path();
                if path.is_dir() {
                    pending.push(path);
                } else {
                    files.push((path.clone(), std::fs::read(&path).expect("read")));
                }
            }
        }
        files.sort();
        files
    }

    #[test]
    fn inspecting_a_regenerating_part_reports_its_final_body() {
        let dir = write_bracket(&bracket_with_hole().expect("model"));
        let result =
            inspect_document_regeneration(dir.path().to_str().expect("path")).expect("inspect");
        assert_eq!(result.status, RegenInspectionStatus::Regenerated);
        assert_eq!(result.failure, None);
        assert_eq!(result.body_feature.as_deref(), Some("feature:hole_mount"));
        assert!(result.volume_m3.unwrap_or(0.0) > 0.0);
    }

    #[test]
    fn inspecting_a_failing_part_names_the_failure_and_leaves_the_document_unchanged() {
        let mut part = bracket_with_hole().expect("model");
        part.add_node(opencad_feature::FeatureNode::new(
            "feature:broken",
            "Broken Extrude",
            opencad_feature::FeatureDefinition::Extrude(opencad_feature::ExtrudeFeature {
                sketch_feature: "feature:missing_sketch".into(),
                profile_ref: "sketch:missing/profile:outer".into(),
                extent: opencad_geometry::ExtrudeExtent::Distance {
                    length: opencad_core::Length::from_meters(0.01),
                },
                operation: opencad_geometry::ExtrudeOperation::NewBody,
                length_expr: None,
                target_feature: None,
            }),
        ))
        .expect("node");
        part.add_dependency("feature:extrude_base", "feature:broken")
            .expect("edge");
        let dir = write_bracket(&part);
        let before = file_bytes(dir.path());

        let result =
            inspect_document_regeneration(dir.path().to_str().expect("path")).expect("inspect");
        assert_eq!(result.status, RegenInspectionStatus::Failed);
        let failure = result.failure.expect("failure");
        assert_eq!(failure.node.as_deref(), Some("feature:broken"));
        assert_eq!(result.body_feature.as_deref(), Some("feature:extrude_base"));
        assert!(result.volume_m3.unwrap_or(0.0) > 0.0);
        assert_eq!(file_bytes(dir.path()), before);

        let json = serde_json::to_value(&failure).expect("json");
        assert_eq!(json["stage"], "feature");
    }

    #[test]
    fn assembly_regen_evaluates_document_assertions() {
        use opencad_core::{AssertionKind, AssertionSeverity};

        let examples = concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples");
        let dir = tempdir().expect("tempdir");
        let document = dir.path().join("assembly_two_brackets.ocad.d");
        copy_dir(
            &Path::new(examples).join("assembly_two_brackets.ocad.d"),
            &document,
        );
        let path = document.to_str().expect("utf-8");
        let mut doc = read_ocad(path).expect("read");
        doc.assertions = vec![
            Assertion::new(
                "assertion:clearance",
                "Brackets clear each other",
                AssertionSeverity::Required,
                AssertionKind::InterferenceAtMost { max_count: 0 },
            ),
            Assertion::new(
                "assertion:bodies",
                "Two placed brackets",
                AssertionSeverity::Required,
                AssertionKind::BodyCount { expected: 2 },
            ),
            Assertion::new(
                "assertion:dof",
                "Spacing mate leaves the right bracket loose",
                AssertionSeverity::Advisory,
                AssertionKind::AssemblyDofAtMost { max_dof: 0 },
            ),
        ];
        write_expanded_dir(path, &doc).expect("write");

        let summary = regen_document(path, false).expect("regen");
        let ids: Vec<_> = summary.assertions.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(
            ids,
            ["assertion:bodies", "assertion:clearance", "assertion:dof"]
        );
        assert!(
            summary.assertions[0].passed,
            "{}",
            summary.assertions[0].message
        );
        assert!(
            summary.assertions[1].passed,
            "{}",
            summary.assertions[1].message
        );
        // The advisory DOF bound fails without blocking regeneration.
        assert!(!summary.assertions[2].passed);
        assert!(summary.assertions[2].message.contains("assembly DOF"));

        doc.assertions[1].kind = AssertionKind::BodyCount { expected: 3 };
        write_expanded_dir(path, &doc).expect("write");
        let error = regen_document(path, false).expect_err("required assertion fails");
        let message = error.to_string();
        assert!(message.contains("assertion:bodies"), "{message}");
        assert!(message.contains("body count 2 == 3"), "{message}");
    }

    /// MCAD-P10-002/P10-005: the committed arm clears the sampled sweep.
    /// Restoring its historical limits folds the hand into the base, so an assertion alone is
    /// refused; the checked-in patch that also narrows the limits lands, and
    /// `regen` reports the sweep.
    #[test]
    fn six_axis_arm_motion_clearance_is_enforced() {
        let examples = concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples");
        let dir = tempdir().expect("tempdir");
        let document = dir.path().join("six_axis_arm.ocad.d");
        copy_dir(&Path::new(examples).join("six_axis_arm.ocad.d"), &document);
        let document = document.to_str().expect("utf-8").to_string();
        let checked = regen_document(&document, false).expect("checked-in arm clears");
        assert_eq!(checked.assertions.len(), 1);
        assert!(checked.assertions[0].passed);

        // Recreate the historical unsafe fixture; the committed example now
        // carries narrowed limits and the required assertion (MCAD-P10-005).
        let mut original = read_ocad(&document).expect("read");
        original.assertions.clear();
        let assembly = original.assembly.as_mut().expect("assembly");
        for joint in &mut assembly.joints {
            if let opencad_assembly::JointMotion::Revolute {
                lower_rad,
                upper_rad,
                ..
            } = &mut joint.motion
            {
                match joint.id.as_str() {
                    "joint:shoulder" => *lower_rad = (-80.0_f64).to_radians(),
                    "joint:elbow" => *upper_rad = 100.0_f64.to_radians(),
                    "joint:wrist_pitch" => *upper_rad = 110.0_f64.to_radians(),
                    _ => {}
                }
            }
        }
        // Empty assertions are omitted by the writer; remove the copied
        // assertion file when constructing this historical test fixture.
        std::fs::remove_file(Path::new(&document).join("graph/assertions.json"))
            .expect("remove fixture assertion file");
        write_expanded_dir(&document, &original).expect("write unsafe fixture");
        let clearance = format!("{examples}/agent/six_axis_arm_motion_clearance_patch.json");
        let patch = |patch_path: &str| {
            crate::patch::patch_document_with_options(&crate::patch::PatchArgs {
                doc_path: document.clone(),
                patch_path: patch_path.to_string(),
                options: Default::default(),
            })
        };

        let mut assertion_only: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&clearance).expect("read patch"))
                .expect("patch json");
        let operations = assertion_only["operations"]
            .as_array_mut()
            .expect("operations");
        operations.retain(|operation| operation["type"] == "add_assertion");
        assert_eq!(operations.len(), 1);
        let assertion_only_path = dir.path().join("assertion_only.json");
        std::fs::write(&assertion_only_path, assertion_only.to_string()).expect("write");
        let error = patch(assertion_only_path.to_str().expect("utf-8"))
            .expect_err("the arm folds into itself");
        let message = error.to_string();
        assert!(message.contains("document was not changed"), "{message}");
        assert!(message.contains("assertion:motion_clearance"), "{message}");
        assert!(
            message.contains("worst instance:forearm at"),
            "the elbow pose is named: {message}"
        );
        assert!(read_ocad(&document).expect("read").assertions.is_empty());

        patch(&clearance).expect("narrowed limits clear every sampled pose");
        let summary = regen_document(&document, false).expect("regen");
        assert_eq!(summary.assertions.len(), 1);
        let result = &summary.assertions[0];
        assert!(result.passed, "{}", result.message);
        assert_eq!(
            result.message,
            "max interference count 0 <= 0 over 78 poses (6 joints × 13 samples)"
        );
    }

    fn copy_dir(from: &Path, to: &Path) {
        std::fs::create_dir_all(to).expect("mkdir");
        for entry in std::fs::read_dir(from).expect("read dir") {
            let entry = entry.expect("entry");
            let target = to.join(entry.file_name());
            if entry.file_type().expect("type").is_dir() {
                copy_dir(&entry.path(), &target);
            } else {
                std::fs::copy(entry.path(), &target).expect("copy");
            }
        }
    }

    /// The scripted inspect-and-repair scenario on the flagship
    /// (MCAD-P6-006, `docs/examples/inspect-and-repair.md`): an unverified
    /// edit breaks the part, inspection names the failing feature and links
    /// it to the edit, and a verified patch repairs it.
    #[test]
    fn the_flagship_inspect_and_repair_scenario() {
        let examples = concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples");
        let dir = tempdir().expect("tempdir");
        let document = dir.path().join("robot_joint_actuator.ocad.d");
        copy_dir(
            &Path::new(examples).join("robot_joint_actuator.ocad.d"),
            &document,
        );
        let document = document.to_str().expect("utf-8").to_string();
        let patch = |name: &str, no_verify: bool| {
            crate::patch::patch_document_with_options(&crate::patch::PatchArgs {
                doc_path: document.clone(),
                patch_path: format!("{examples}/agent/{name}"),
                options: crate::patch::PatchOptions {
                    no_verify,
                    ..Default::default()
                },
            })
        };

        // 1. The 80 mm bore splits the part; only an unverified edit lands.
        assert!(patch("repair_shaft_bore_break_patch.json", false).is_err());
        patch("repair_shaft_bore_break_patch.json", true).expect("staged edit");

        // 2. Inspection names the failing feature, which is not the edited one.
        let broken = inspect_document_regeneration(&document).expect("inspect");
        let failure = broken.failure.expect("failure");
        assert_eq!(failure.stage, opencad_feature::RegenerationStage::Feature);
        assert_eq!(failure.node.as_deref(), Some("feature:radial_ribs"));
        assert!(failure.error.contains("got 2"), "{}", failure.error);
        assert_eq!(
            failure.blocked_features,
            vec!["feature:mounting_ears", "feature:mounting_holes"]
        );
        assert_eq!(
            broken.body_feature.as_deref(),
            Some("feature:pcd_fasteners")
        );

        // 3. The parameter intent links the edit to the failure.
        let query = opencad_ai::DesignQuery::InspectParameter {
            id: "param:shaft_diameter".into(),
        };
        let intent =
            opencad_ai::run_query(&read_ocad(&document).expect("read").into_query_params(query))
                .expect("intent");
        let opencad_ai::QueryResult::ParameterIntent { item } = intent else {
            panic!("unexpected {intent:?}");
        };
        assert!(item
            .predicted_dirty_features
            .iter()
            .any(|id| id == "feature:radial_ribs"));

        // 4. A verified repair regenerates the whole part again.
        patch("repair_shaft_bore_fix_patch.json", false).expect("repair");
        let repaired = inspect_document_regeneration(&document).expect("inspect");
        assert_eq!(repaired.status, RegenInspectionStatus::Regenerated);
        assert_eq!(
            repaired.body_feature.as_deref(),
            Some("feature:mounting_holes")
        );
        let mass = repaired.mass_kg.expect("mass");
        assert!((0.5..0.61).contains(&mass), "{mass} kg");
    }

    #[test]
    fn inspecting_an_assembly_is_rejected() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../examples/assembly_two_brackets.ocad.d"
        );
        let error = inspect_document_regeneration(path).expect_err("assembly");
        assert!(error.to_string().contains("part documents"), "{error}");
    }
}
