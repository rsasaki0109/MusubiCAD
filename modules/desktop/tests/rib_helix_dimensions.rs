//! MCAD-P17-068: sizes of made ribs and helical sweeps change in the feature
//! tree (integration test: requires OCCT).
use opencad_ai::DesignPatch;
use opencad_core::Result;
use opencad_desktop::editor::*;
use opencad_feature::FeatureDefinition;
use opencad_file::{
    apply_patch_to_document, document_design_state, read_ocad, DocumentHistory, OcadDocument,
};
use opencad_kernel_occt::OcctGeometryKernel;
use std::f64::consts::PI;

fn example(name: &str) -> OcadDocument {
    let root = env!("CARGO_MANIFEST_DIR");
    read_ocad(format!("{root}/../../examples/{name}.ocad.d")).unwrap()
}

/// Volume in cubic millimetres after the edit.
fn set(doc: &mut OcadDocument, id: &str, field: &str, expr: &str) -> Result<f64> {
    let revision = feature_tree(doc)?.revision;
    let edit = FeatureEdit::SetExpression {
        id: id.into(),
        field: field.into(),
        expr: expr.into(),
    };
    let history = &mut DocumentHistory::default();
    let kernel = OcctGeometryKernel::new();
    let result = apply_feature_edit_with_kernel(doc, &revision, edit, history, &kernel)?;
    Ok(result.evidence.volume_m3.unwrap() * 1e9)
}

fn fields(doc: &OcadDocument, id: &str) -> Vec<(String, String)> {
    let tree = feature_tree(doc).unwrap();
    let row = tree.rows.into_iter().find(|r| r.id == id).unwrap();
    let pairs = row.fields.into_iter().map(|f| (f.field, f.expr));
    pairs.collect()
}

fn pairs(wanted: &[(&str, &str)]) -> Vec<(String, String)> {
    let own = |(a, b): &(&str, &str)| (a.to_string(), b.to_string());
    wanted.iter().map(own).collect()
}

fn near(actual: f64, wanted: f64) {
    assert!(
        (actual - wanted).abs() < 1e-3,
        "{actual} instead of {wanted}"
    );
}

fn refuses(doc: &mut OcadDocument, id: &str, cases: &[(&str, &str)]) {
    let state = document_design_state(doc);
    for (field, expr) in cases {
        assert!(set(doc, id, field, expr).is_err(), "{field} {expr}");
    }
    assert_eq!(document_design_state(doc), state);
}

#[test]
fn a_made_rib_can_change_its_sizes() {
    // Plate 80 x 60 x 4 mm; the rib runs 40 mm.
    let mut doc = example("rib_plate");
    let id = "feature:rib";
    let offered = [
        ("thickness_expr", "rib_thickness"),
        ("length_expr", "rib_height"),
    ];
    assert_eq!(fields(&doc, id), pairs(&offered));
    let volume = |thickness: f64, height: f64| 19200. + 40. * thickness * height;
    near(
        set(&mut doc, id, "thickness_expr", "6 mm").unwrap(),
        volume(6., 12.),
    );
    let height = set(&mut doc, id, "length_expr", "rib_height + 0.5 cm");
    near(height.unwrap(), volume(6., 17.));
    let cases = [
        ("thickness_expr", "0 mm"),
        ("thickness_expr", "6"),
        ("length_expr", "-3 mm"),
        ("length_expr", "10 deg"),
        ("draft_angle", "3 deg"),
    ];
    refuses(&mut doc, id, &cases);

    let node = doc.feature_nodes.iter_mut().find(|n| n.id == id);
    let FeatureDefinition::Rib(rib) = &mut node.unwrap().definition else {
        panic!("rib");
    };
    (rib.thickness_expr, rib.length_expr) = (None, None);
    let offered = [("thickness_expr", "4 mm"), ("length_expr", "12 mm")];
    assert_eq!(fields(&doc, id), pairs(&offered));
}

#[test]
fn a_made_tapered_rib_can_change_its_sizes_and_angle() {
    // Block 40 x 30 x 10 mm; the rib runs 30 mm.
    let mut doc = example("tapered_rib_plate");
    let id = "feature:rib";
    let offered = [
        ("base_thickness", "rib_thickness"),
        ("rib_height", "rib_height"),
        ("draft_angle", "rib_angle_rad"),
    ];
    assert_eq!(fields(&doc, id), pairs(&offered));
    let volume =
        |base: f64, height: f64, slope: f64| 12000. + 30. * height * (base - height * slope);
    near(
        set(&mut doc, id, "base_thickness", "6 mm").unwrap(),
        volume(6., 20., 0.05),
    );
    near(
        set(&mut doc, id, "rib_height", "12 mm").unwrap(),
        volume(6., 12., 0.05),
    );
    let slope = 4_f64.to_radians().tan();
    near(
        set(&mut doc, id, "draft_angle", "4 deg").unwrap(),
        volume(6., 12., slope),
    );
    near(
        set(&mut doc, id, "draft_angle", "-4 deg").unwrap(),
        volume(6., 12., -slope),
    );
    let cases = [
        ("draft_angle", "20 deg"), // The sides would meet below the top.
        ("draft_angle", "4 mm"),
        ("rib_height", "rib_angle_rad"),
        ("base_thickness", "0 mm"),
        ("thickness_expr", "3 mm"),
    ];
    refuses(&mut doc, id, &cases);
}

#[test]
fn a_made_coil_can_change_its_pitch_and_height() {
    let mut doc = OcadDocument::new(example("bracket").metadata);
    let coil = include_str!("../../../examples/agent/author_coil_spring_patch.json");
    let patch: DesignPatch = serde_json::from_str(coil).unwrap();
    apply_patch_to_document(&mut doc, &patch).unwrap();
    let node = doc
        .feature_nodes
        .iter()
        .find(|n| matches!(n.definition, FeatureDefinition::HelixSweep(_)));
    let id = node.unwrap().id.clone();
    let names: Vec<_> = fields(&doc, &id).into_iter().map(|(f, _)| f).collect();
    assert_eq!(names, ["pitch_expr", "height_expr"]);
    // Wire radius 1 mm on a 10 mm coil. OCCT approximates the helical
    // faces; the largest error seen is 6.2e-4, at 3 turns.
    let turns = |n: f64| 20. * PI * PI * n;
    for (field, expr, n) in [
        ("pitch_expr", "4 mm", 5.),
        ("height_expr", "10 mm", 2.5),
        ("height_expr", "12 mm", 3.),
    ] {
        let volume = set(&mut doc, &id, field, expr).unwrap();
        let wanted = turns(n);
        assert!(
            (volume / wanted - 1.).abs() < 1e-3,
            "{volume}, not {wanted}"
        );
    }
    let cases = [
        ("pitch_expr", "0 mm"),
        ("pitch_expr", "0.001 mm"), // Too many turns.
        ("height_expr", "10"),
        ("height_expr", "90 deg"),
        ("length_expr", "10 mm"),
    ];
    refuses(&mut doc, &id, &cases);
}
