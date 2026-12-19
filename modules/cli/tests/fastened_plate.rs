//! MCAD-P18-008: the fastener library example. A plate carries four screws
//! from the pinned `fasteners` library, two at the default 10 mm length and
//! two overridden to 12 mm (OCCT).

use std::f64::consts::PI;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use opencad_assembly::{
    detect_interferences, regenerate_assembly_with_libraries, ChildPart, LibraryResolver,
    ResolvedChild,
};
use opencad_feature::FeatureRegistry;
use opencad_file::read_expanded_dir;
use opencad_kernel_occt::OcctGeometryKernel;
use serde_json::{json, Value};

const MM: f64 = 1e-3;
/// Exact B-rep volumes of cylinders and boxes agree far below this.
const VOLUME_TOLERANCE_M3: f64 = 1e-12;

fn examples() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples")
}

fn example() -> PathBuf {
    examples().join("fastened_plate.ocad.d")
}

/// The simplified ISO 4762 screw: head `1.5 d` across and `d` tall, plus a
/// shank of diameter `d` and length `length`. No socket or thread.
fn screw_volume_m3(d_mm: f64, length_mm: f64) -> f64 {
    let (d, length) = (d_mm * MM, length_mm * MM);
    let head = 1.5 * d;
    PI / 4. * (head * head * d + d * d * length)
}

/// 80 x 60 x 6 mm plate with four 3.4 mm through holes.
fn plate_volume_m3() -> f64 {
    let hole = 3.4 * MM;
    80. * MM * 60. * MM * 6. * MM - 4. * PI / 4. * hole * hole * 6. * MM
}

fn musubicad(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_musubicad"))
        .args(args)
        .output()
        .expect("CLI")
}

#[test]
fn screws_regenerate_on_the_plate_without_interference() {
    let root = example();
    let document = read_expanded_dir(&root).expect("read");
    let assembly = document.assembly.clone().expect("assembly");
    let libraries = LibraryResolver::load(&root).expect("library table");
    let kernel = OcctGeometryKernel::new();
    let mut loader = |path: &Path| {
        let child = read_expanded_dir(path)?;
        Ok(ResolvedChild::Part(Box::new(ChildPart {
            doc_id: child.metadata.id.clone(),
            parameters: child.parameters.clone(),
            semantic_refs: child.semantic_refs.clone(),
            part: child.into_part_model(),
        })))
    };
    let report = regenerate_assembly_with_libraries(
        &assembly,
        &document.metadata.id,
        &root,
        &kernel,
        &FeatureRegistry::with_defaults(),
        &mut loader,
        Some(&libraries),
    )
    .expect("regen");
    assert_eq!((report.instance_count, report.successful_instances), (5, 5));
    let expected =
        plate_volume_m3() + 2. * screw_volume_m3(3., 10.) + 2. * screw_volume_m3(3., 12.);
    let volume = report.scene.mass.expect("mass").volume_m3;
    assert!(
        (volume - expected).abs() < VOLUME_TOLERANCE_M3,
        "{volume} m^3 vs {expected} m^3"
    );
    // Heads rest on the plate top and shanks pass through clearance holes:
    // touching but never overlapping.
    let interferences = detect_interferences(&kernel, &report.scene, 1e-12).expect("interferences");
    assert!(interferences.is_empty(), "{interferences:?}");
}

#[test]
fn bom_lists_each_screw_length_once_and_matches_the_committed_tables() {
    let dir = tempfile::tempdir().expect("tempdir");
    for extension in ["json", "csv"] {
        let output = dir.path().join(format!("bom.{extension}"));
        let run = musubicad(&[
            "bom",
            example().to_str().expect("path"),
            "--output",
            output.to_str().expect("path"),
        ]);
        assert!(
            run.status.success(),
            "{}",
            String::from_utf8_lossy(&run.stderr)
        );
        assert_eq!(
            fs::read_to_string(&output).expect("output"),
            fs::read_to_string(examples().join(format!("fastened_plate.bom.{extension}")))
                .expect("committed BOM"),
            "{extension}"
        );
    }
    let bom: Value = serde_json::from_str(
        &fs::read_to_string(examples().join("fastened_plate.bom.json")).expect("BOM"),
    )
    .expect("json");
    assert_eq!(
        (&bom["leaf_part_count"], &bom["leaf_instance_count"]),
        (&json!(3), &json!(5))
    );
    let lines: Vec<_> = bom["rows"]
        .as_array()
        .expect("rows")
        .iter()
        .map(|row| {
            (
                row["library"]["entry"].clone(),
                row["library"]["parameter_overrides"].clone(),
                row["quantity"].clone(),
            )
        })
        .collect();
    assert_eq!(
        lines,
        vec![
            (Value::Null, Value::Null, json!(1)),
            (json!("iso4762_screw"), Value::Null, json!(2)),
            (json!("iso4762_screw"), json!({"length": "12 mm"}), json!(2)),
        ]
    );
}

#[test]
fn library_verify_matches_the_analytic_screw_volumes() {
    let run = musubicad(&[
        "lib",
        "verify",
        "--project-root",
        example().to_str().expect("path"),
    ]);
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    let report: Value = serde_json::from_slice(&run.stdout).expect("json");
    let cases = report["libraries"][0]["entries"][0]["cases"]
        .as_array()
        .expect("cases");
    let expected = [
        (json!(null), screw_volume_m3(3., 10.)),
        (json!({"length": "6 mm"}), screw_volume_m3(3., 6.)),
        (json!({"length": "20 mm"}), screw_volume_m3(3., 20.)),
        (json!({"nominal_d": "3 mm"}), screw_volume_m3(3., 10.)),
        (json!({"nominal_d": "4 mm"}), screw_volume_m3(4., 10.)),
    ];
    assert_eq!(cases.len(), expected.len());
    for (case, (overrides, volume)) in cases.iter().zip(expected) {
        assert_eq!(
            case.get("parameter_overrides")
                .cloned()
                .unwrap_or(json!(null)),
            overrides
        );
        let actual = case["volume_m3"].as_f64().expect("volume");
        assert!(
            (actual - volume).abs() < VOLUME_TOLERANCE_M3,
            "{overrides}: {actual} m^3 vs {volume} m^3"
        );
    }
}

#[test]
fn search_finds_the_screw_by_tag() {
    let run = musubicad(&[
        "lib",
        "search",
        "cap screw",
        "--project-root",
        example().to_str().expect("path"),
    ]);
    assert!(run.status.success());
    let found: Value = serde_json::from_slice(&run.stdout).expect("json");
    assert_eq!(found["matches"][0]["reference"], "fasteners:iso4762_screw");
    assert_eq!(
        found["matches"][0]["exposed_parameters"],
        json!(["length", "nominal_d"])
    );
}
