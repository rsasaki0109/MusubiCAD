//! ADR-013 acceptance: every part example is rebuilt from an empty document
//! using only structural `DesignPatch` operations, and the rebuilt document
//! regenerates to the same OCCT geometry (integration test: requires OCCT).
//!
//! Source data must match exactly.  Derived data is compared semantically:
//! sketch profiles and solve state are recomputed by regeneration, and
//! Feature Graph edge order is cosmetic for the five templates that list
//! pattern edges target-first (see `feature_graph_derivation.rs`).

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use opencad_ai::authoring_patch;
use opencad_feature::FeatureRegistry;
use opencad_file::expanded_dir::serialize_document_files;
use opencad_file::{apply_patch_to_document, document_design_state, read_ocad, OcadDocument};
use opencad_geometry::GeometryKernel;
use opencad_kernel_occt::OcctGeometryKernel;
use opencad_sketch::{Sketch, SolveState};

/// Volume agreement between the rebuilt and the checked-in document after
/// OCCT regeneration, in cubic meters.
const VOLUME_TOLERANCE_M3: f64 = 1e-12;

/// Bounding-box corner agreement after OCCT regeneration, in meters.
const BOUNDS_TOLERANCE_M: f64 = 1e-9;

/// Density used only to exercise mass properties, in kg/m^3.
const DENSITY_KG_PER_M3: f64 = 2700.0;

const COSMETIC_EDGE_ORDER: [&str; 5] = [
    "bracket_hole_ring.ocad.d",
    "bracket_hole_row.ocad.d",
    "bracket_pin_mirror.ocad.d",
    "bracket_pin_ring.ocad.d",
    "bracket_pin_row.ocad.d",
];

fn examples() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples")
}

fn rebuild(source: &OcadDocument) -> OcadDocument {
    let patch = authoring_patch(&document_design_state(source)).expect("authoring patch");
    let mut rebuilt = OcadDocument::new(source.metadata.clone());
    apply_patch_to_document(&mut rebuilt, &patch).expect("apply authoring patch");
    rebuilt
}

/// Sketch source data only: derived profiles and solve state are cleared.
fn authored(sketches: &[Sketch]) -> Vec<Sketch> {
    sketches
        .iter()
        .cloned()
        .map(|mut sketch| {
            sketch.profiles.clear();
            sketch.solve_state = SolveState::Unknown;
            sketch
        })
        .collect()
}

/// Examples that hold only a sketch and datums, ready for a first feature.
const BODY_FREE: [&str; 3] = [
    "native_loft_sections.ocad.d",
    "native_revolve_profile.ocad.d",
    "native_sweep_sketches.ocad.d",
];

/// Regenerate with OCCT and return `(volume_m3, bounds_min_m, bounds_max_m)`,
/// or `None` when the document has no body.
fn occt_geometry(doc: &OcadDocument) -> Option<(f64, [f64; 3], [f64; 3])> {
    let parameters = doc.parameters.clone();
    let semantic_refs = doc.semantic_refs.clone();
    let mut model = doc.clone().into_part_model();
    let kernel = OcctGeometryKernel::new();
    model
        .regenerate(
            &kernel,
            &FeatureRegistry::with_defaults(),
            Some(&parameters),
            Some(&semantic_refs),
        )
        .expect("regenerate");
    let body = model.active_body()?;
    let mass = kernel
        .mass_properties(body, DENSITY_KG_PER_M3)
        .expect("mass");
    let bounds = kernel.bounding_box(body).expect("bounds");
    Some((mass.volume_m3, bounds.min, bounds.max))
}

fn part_examples() -> Vec<(String, OcadDocument)> {
    let mut paths: Vec<PathBuf> = std::fs::read_dir(examples())
        .expect("examples")
        .map(|entry| entry.expect("entry").path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "d"))
        .collect();
    paths.sort();
    paths
        .into_iter()
        .map(|path| {
            let name = path.file_name().unwrap().to_string_lossy().to_string();
            (name, read_ocad(&path).expect("read"))
        })
        .filter(|(_, doc)| {
            (!doc.feature_nodes.is_empty() || !doc.sketches.is_empty())
                && doc.assembly.is_none()
                && doc.drawing.is_none()
        })
        .collect()
}

#[test]
fn every_part_example_is_rebuilt_from_structural_patches() {
    let parts = part_examples();
    // Include the reviewed-curve source fixture in the full native patch-rebuild corpus.
    assert_eq!(parts.len(), 42);
    assert!(parts
        .iter()
        .any(|(name, _)| name == "physical_rectangular_revolve.ocad.d"));
    assert!(parts
        .iter()
        .any(|(name, _)| name == "native_hole_stock.ocad.d"));
    assert!(parts
        .iter()
        .any(|(name, _)| name == "selected_curve_edit.ocad.d"));
    assert!(parts
        .iter()
        .any(|(name, _)| name == "selected_offset.ocad.d"));
    assert!(parts
        .iter()
        .any(|(name, _)| name == "faceted_circular_fillet.ocad.d"));
    assert!(parts
        .iter()
        .any(|(name, _)| name == "nominal_metric_thread.ocad.d"));
    for (name, source) in parts {
        let rebuilt = rebuild(&source);
        assert_eq!(rebuilt.parameters, source.parameters, "{name}: parameters");
        assert_eq!(
            rebuilt.feature_nodes, source.feature_nodes,
            "{name}: features"
        );
        assert_eq!(rebuilt.semantic_refs, source.semantic_refs, "{name}: refs");
        assert_eq!(rebuilt.assertions, source.assertions, "{name}: assertions");
        assert_eq!(
            authored(&rebuilt.sketches),
            authored(&source.sketches),
            "{name}: sketches"
        );
        assert_eq!(
            rebuilt.feature_graph.ordered_ids(),
            source.feature_graph.ordered_ids(),
            "{name}: feature order"
        );
        if COSMETIC_EDGE_ORDER.contains(&name.as_str()) {
            let edges = |doc: &OcadDocument| -> BTreeSet<(String, String)> {
                doc.feature_graph
                    .dependency_edges()
                    .iter()
                    .map(|edge| (edge.source.clone(), edge.target.clone()))
                    .collect()
            };
            assert_eq!(edges(&rebuilt), edges(&source), "{name}: edge set");
        } else {
            assert_eq!(rebuilt.feature_graph, source.feature_graph, "{name}: graph");
        }

        if source.feature_nodes.is_empty() {
            continue;
        }
        let (expected, actual) = (occt_geometry(&source), occt_geometry(&rebuilt));
        if BODY_FREE.contains(&name.as_str()) {
            assert!(expected.is_none() && actual.is_none(), "{name}: body");
            continue;
        }
        let expected = expected.unwrap_or_else(|| panic!("{name}: source body"));
        let actual = actual.unwrap_or_else(|| panic!("{name}: rebuilt body"));
        assert!(expected.0 > 0.0, "{name}: empty source body");
        assert!(
            (expected.0 - actual.0).abs() <= VOLUME_TOLERANCE_M3,
            "{name}: volume {} m^3 differs from {} m^3",
            actual.0,
            expected.0
        );
        for axis in 0..3 {
            assert!(
                (expected.1[axis] - actual.1[axis]).abs() <= BOUNDS_TOLERANCE_M
                    && (expected.2[axis] - actual.2[axis]).abs() <= BOUNDS_TOLERANCE_M,
                "{name}: bounds differ on axis {axis}"
            );
        }
    }
}

#[test]
fn assembly_and_drawing_examples_are_rebuilt_byte_for_byte() {
    let mut paths: Vec<PathBuf> = std::fs::read_dir(examples())
        .expect("examples")
        .map(|entry| entry.expect("entry").path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "d"))
        .collect();
    paths.sort();
    let mut checked = Vec::new();
    for path in paths {
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        let source = read_ocad(&path).expect("read");
        if source.assembly.is_none() && source.drawing.is_none() {
            continue;
        }
        let rebuilt = rebuild(&source);
        assert_eq!(rebuilt.assembly, source.assembly, "{name}: assembly");
        assert_eq!(rebuilt.drawing, source.drawing, "{name}: drawing");
        assert_eq!(
            serialize_document_files(&rebuilt).expect("serialize"),
            serialize_document_files(&source).expect("serialize"),
            "{name}: files"
        );
        checked.push(name);
    }
    assert_eq!(
        checked,
        vec![
            "angular_plate_drawing.ocad.d",
            "articulated_copies.ocad.d",
            "assembly_two_brackets.ocad.d",
            "bom_nested_assembly.ocad.d",
            "bracket_front_view.ocad.d",
            "coupled_arm.ocad.d",
            "detail_plate_drawing.ocad.d",
            "fastened_plate.ocad.d",
            "library_brackets.ocad.d",
            "parent_context_hinge.ocad.d",
            "parent_context_slider.ocad.d",
            "printable_plate_drawing.ocad.d",
            "radial_plate_drawing.ocad.d",
            "robot_arm_assembly.ocad.d",
            "robot_arm_assembly_drawing.ocad.d",
            "section_plate_drawing.ocad.d",
            "semantic_bracket_drawing.ocad.d",
            "six_axis_arm.ocad.d",
            "title_plate_drawing.ocad.d",
        ]
    );
}

#[test]
fn rebuilt_bracket_matches_checked_in_files_byte_for_byte() {
    let source = read_ocad(examples().join("bracket.ocad.d")).expect("bracket");
    let rebuilt = rebuild(&source);
    let (expected, actual) = (
        serialize_document_files(&source).expect("serialize"),
        serialize_document_files(&rebuilt).expect("serialize"),
    );
    assert_eq!(
        expected.keys().collect::<Vec<_>>(),
        actual.keys().collect::<Vec<_>>()
    );
    for (path, bytes) in &expected {
        // Sketch solve state is derived and compared semantically above;
        // the checksum manifest differs only by the sketches.json digest.
        if Path::new(path).ends_with("sketches.json") || path == "checksums.json" {
            continue;
        }
        assert_eq!(&actual[path], bytes, "{path} differs");
    }
}
