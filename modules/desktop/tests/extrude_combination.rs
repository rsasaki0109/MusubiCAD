//! ADR-128 independent physical, source, refusal and history acceptance
//! (integration test: requires OCCT).
use opencad_ai::{DesignPatch, PatchOperation};
use opencad_core::{DocumentId, DocumentMetadata};
use opencad_desktop::editor::*;
use opencad_feature::FeatureRegistry;
use opencad_file::{apply_patch_to_document, document_design_state, DocumentHistory, OcadDocument};
use opencad_geometry::{GeometryKernel, MassProperties};
use opencad_kernel_occt::OcctGeometryKernel;
use std::f64::consts::PI;
use ExtrudeMode::{Cut, Join, NewBody};

/// Outlines on XY and on planes 15 mm and 40 mm above it, without a body.
fn fixture_with(change: impl Fn(&str) -> String) -> OcadDocument {
    let mut doc = OcadDocument::new(DocumentMetadata::new(
        DocumentId::new("doc:extrude_steps").unwrap(),
        "Steps",
    ));
    let text = change(include_str!(
        "../../../examples/agent/create_native_loft_sections_patch.json"
    ));
    let patch: DesignPatch = serde_json::from_str(&text).unwrap();
    apply_patch_to_document(&mut doc, &patch).unwrap();
    doc
}

fn fixture() -> OcadDocument {
    fixture_with(str::to_owned)
}

fn extrude(outline: &str, length: &str, mode: ExtrudeMode) -> FeatureEdit {
    FeatureEdit::CreateExtrude {
        id: format!(
            "feature:{outline}_{}",
            if mode == Cut { "cut" } else { "add" }
        ),
        name: format!("Extruded {outline}"),
        sketch_feature: format!("feature:{outline}"),
        profile_ref: format!("sketch:{outline}/profile:outer"),
        through_all: length.is_empty(),
        length_expr: length.into(),
        mode,
        reversed: false,
        symmetric: false,
        back_length_expr: String::new(),
    }
}

/// An empty length cuts through all. The form lists profiles by ID, not by reference; use what it lists.
fn listed(doc: &OcadDocument, mut edit: FeatureEdit) -> FeatureEdit {
    if let FeatureEdit::CreateExtrude {
        sketch_feature,
        profile_ref,
        ..
    } = &mut edit
    {
        let tree = feature_tree(doc).unwrap();
        let row = tree.rows.iter().find(|r| &r.id == sketch_feature).unwrap();
        *profile_ref = row.closed_profiles[0].clone();
    }
    edit
}

fn plan(doc: &OcadDocument, edit: FeatureEdit) -> opencad_core::Result<FeatureEditPlan> {
    let revision = feature_tree(doc).unwrap().revision;
    plan_feature_edit_with_kernel(
        doc,
        &revision,
        listed(doc, edit),
        &OcctGeometryKernel::new(),
    )
}

fn apply(doc: &mut OcadDocument, history: &mut DocumentHistory, edit: FeatureEdit) {
    let (revision, edit) = (feature_tree(doc).unwrap().revision, listed(doc, edit));
    apply_feature_edit_with_kernel(doc, &revision, edit, history, &OcctGeometryKernel::new())
        .unwrap();
}

fn mass(doc: &OcadDocument) -> MassProperties {
    let kernel = OcctGeometryKernel::new();
    let mut model = doc.clone().into_part_model();
    model
        .regenerate(
            &kernel,
            &FeatureRegistry::with_defaults(),
            Some(&doc.parameters),
            Some(&doc.semantic_refs),
        )
        .unwrap();
    kernel
        .mass_properties(model.active_body().unwrap(), 1.)
        .unwrap()
}

fn near(actual: f64, wanted: f64) {
    assert!(
        (actual - wanted).abs() <= wanted.abs() * 1e-7 + 1e-6,
        "{actual} instead of {wanted}"
    );
}

#[test]
fn a_boss_a_pocket_and_a_hole_have_their_volume_and_place() {
    let mut doc = fixture();
    let mut history = DocumentHistory::default();
    let first = plan(&doc, extrude("block_low", "mid_height", NewBody)).unwrap();
    assert!(first.combination.is_none());
    apply(
        &mut doc,
        &mut history,
        extrude("block_low", "mid_height", NewBody),
    );

    // The boss stands on the block, so nothing overlaps.
    let boss = extrude("block_mid", "10 mm", Join);
    let reviewed = plan(&doc, boss.clone()).unwrap();
    let combined = reviewed.combination.unwrap();
    assert_eq!(combined.target_feature, "feature:block_low_add");
    assert_eq!(combined.target_name, "Extruded block_low");
    near(combined.changed_volume_m3 * 1e9, 24. * 20. * 10.);
    let before = document_design_state(&doc);
    apply(&mut doc, &mut history, boss);
    let boss_state = document_design_state(&doc);
    near(mass(&doc).volume_m3 * 1e9, 18000. + 4800.);

    // From the plane at 15 mm the cut runs down into the block; the boss above
    // keeps its material, which only the centre of mass can tell.
    apply(&mut doc, &mut history, extrude("bore_mid", "6 mm", Cut));
    let (measured, pocket) = (mass(&doc), 25. * PI * 6.);
    let volume = 22800. - pocket;
    near(measured.volume_m3 * 1e9, volume);
    for (axis, moment) in [
        (0, 4800. * 2. - pocket * 2.),
        (1, 4800. - pocket),
        (2, 18000. * 7.5 + 4800. * 20. - pocket * 12.),
    ] {
        near(measured.center_of_mass[axis] * 1e3, moment / volume);
    }

    // From XY the cut runs up. It takes less than its own volume here, because
    // it passes through the pocket (whole inside it) and out of the 15 mm block
    // into the 24 x 20 mm boss.
    let hole = plan(&doc, extrude("bore_low", "60 mm", Cut)).unwrap();
    let hole = hole.combination.unwrap();
    near(hole.extrude_volume_m3 * 1e9, 64. * PI * 60.);
    near(hole.changed_volume_m3 * 1e9, 64. * PI * 25. - pocket);

    // Parameters keep driving the finished part.
    let patch = DesignPatch::new(vec![PatchOperation::SetParameter {
        id: "param:mid_height".into(),
        expr: "20 mm".into(),
    }]);
    let mut taller = doc.clone();
    apply_patch_to_document(&mut taller, &patch).unwrap();
    near(mass(&taller).volume_m3 * 1e9, 24000. + 4800. - pocket);

    // Undo restores each step exactly.
    for wanted in [&boss_state, &before] {
        history.undo(&mut doc).unwrap();
        assert_eq!(&document_design_state(&doc), wanted);
    }
}

#[test]
fn an_ellipse_can_be_cut_and_joined() {
    let mut doc = fixture_with(|text| {
        let mut patch: serde_json::Value = serde_json::from_str(text).unwrap();
        for operation in patch["operations"].as_array_mut().unwrap() {
            if operation["entity"]["id"] == "ent:mid_circle" {
                operation["entity"] = serde_json::json!({
                    "type": "ellipse", "id": "ent:mid_circle", "center": "ent:mid_center",
                    "major_radius": "6 mm", "minor_radius": "4 mm", "axis_angle": "30 deg"
                });
            }
        }
        patch.to_string()
    });
    let mut history = DocumentHistory::default();
    apply(
        &mut doc,
        &mut history,
        extrude("block_low", "15 mm", NewBody),
    );
    let joined = plan(&doc, extrude("bore_mid", "5 mm", Join)).unwrap();
    near(
        joined.combination.unwrap().changed_volume_m3 * 1e9,
        24. * PI * 5.,
    );
    let through = plan(&doc, extrude("bore_mid", "", Cut)).unwrap();
    // OCCT approximates where an ellipse meets a face; the plan allows 1e-6.
    let (removed, wanted) = (
        through.combination.unwrap().changed_volume_m3 * 1e9,
        24. * PI * 15.,
    );
    assert!((removed - wanted).abs() <= wanted * 1e-6, "{removed}");
    apply(&mut doc, &mut history, extrude("bore_mid", "5 mm", Cut));
    near(mass(&doc).volume_m3 * 1e9, 18000. - 24. * PI * 5.);
}

#[test]
fn useless_or_broken_combinations_are_refused_without_a_change() {
    let mut doc = fixture();
    let refused = |doc: &OcadDocument, edit: FeatureEdit, reason: &str| {
        let error = plan(doc, edit).unwrap_err().to_string();
        assert!(error.contains(reason), "{error}");
    };
    refused(&doc, extrude("block_low", "5 mm", Join), "no body yet");
    refused(&doc, extrude("block_low", "5 mm", Cut), "no body yet");
    let mut history = DocumentHistory::default();
    apply(
        &mut doc,
        &mut history,
        extrude("block_low", "15 mm", NewBody),
    );
    let (state, past) = (document_design_state(&doc), history.clone());
    // 25 mm above the block.
    refused(&doc, extrude("block_top", "5 mm", Join), "not one solid");
    refused(
        &doc,
        extrude("block_top", "5 mm", Cut),
        "along the plane's direction",
    );
    // Inside the block, and the whole block.
    refused(
        &doc,
        extrude("bore_low", "5 mm", Join),
        "not change the body",
    );
    refused(&doc, extrude("block_low", "15 mm", Cut), "not one solid");
    refused(&doc, extrude("bore_low", "0 mm", Cut), "positive");
    refused(&doc, extrude("bore_low", "5", Cut), "explicit units");
    let revision = feature_tree(&doc).unwrap().revision;
    let kernel = OcctGeometryKernel::new();
    for (revision, edit) in [
        ("stale", listed(&doc, extrude("bore_low", "5 mm", Cut))),
        (&*revision, extrude("bore_low", "5 mm", Cut)),
    ] {
        let edit = match edit {
            FeatureEdit::CreateExtrude {
                id,
                name,
                sketch_feature,
                length_expr,
                mode,
                through_all,
                reversed,
                symmetric,
                back_length_expr,
                profile_ref,
            } => FeatureEdit::CreateExtrude {
                profile_ref: if revision == "stale" {
                    profile_ref
                } else {
                    "profile:absent".into()
                },
                id,
                name,
                sketch_feature,
                length_expr,
                mode,
                through_all,
                reversed,
                symmetric,
                back_length_expr,
            },
            other => other,
        };
        assert!(
            apply_feature_edit_with_kernel(&mut doc, revision, edit, &mut history, &kernel)
                .is_err()
        );
    }
    assert_eq!(document_design_state(&doc), state);
    assert_eq!(history, past);
}

#[test]
fn a_cut_that_splits_the_body_is_refused() {
    // The middle outline becomes a slot, 4 mm wide and longer than the block.
    let mut doc = fixture_with(|text| {
        text.replace("\"-10 mm\"", "\"-2 mm\"")
            .replace("\"14 mm\"", "\"2 mm\"")
            .replace("\"-9 mm\"", "\"-20 mm\"")
            .replace("\"11 mm\"", "\"20 mm\"")
    });
    let mut history = DocumentHistory::default();
    apply(
        &mut doc,
        &mut history,
        extrude("block_low", "15 mm", NewBody),
    );
    let error = plan(&doc, extrude("block_mid", "15 mm", Cut)).unwrap_err();
    assert!(error.to_string().contains("not one solid"), "{error}");
    let groove = plan(&doc, extrude("block_mid", "5 mm", Cut)).unwrap();
    near(
        groove.combination.unwrap().changed_volume_m3 * 1e9,
        4. * 30. * 5.,
    );
}

#[test]
fn the_mode_is_optional_and_checked() {
    let old = serde_json::json!({"operation": "create_extrude", "id": "feature:a", "name": "A",
        "sketch_feature": "feature:b", "profile_ref": "p", "length_expr": "5 mm"});
    let edit: FeatureEdit = serde_json::from_value(old.clone()).unwrap();
    assert!(matches!(
        edit,
        FeatureEdit::CreateExtrude { mode: NewBody, .. }
    ));
    assert_eq!(serde_json::to_value(&edit).unwrap(), old);
    for (mode, valid) in [("join", true), ("cut", true), ("intersect", false)] {
        let mut value = old.clone();
        value["mode"] = mode.into();
        assert_eq!(serde_json::from_value::<FeatureEdit>(value).is_ok(), valid);
    }
}

#[test]
fn a_cut_through_all_follows_the_thickness() {
    let set = |doc: &OcadDocument, expr: &str| {
        let mut doc = doc.clone();
        let patch = DesignPatch::new(vec![PatchOperation::SetParameter {
            id: "param:mid_height".into(),
            expr: expr.into(),
        }]);
        apply_patch_to_document(&mut doc, &patch).unwrap();
        doc
    };
    for (outline, area) in [("bore_low", 64. * PI), ("bore_top", 49. * PI)] {
        let mut doc = fixture();
        let mut history = DocumentHistory::default();
        apply(
            &mut doc,
            &mut history,
            extrude("block_low", "mid_height", NewBody),
        );
        let reviewed = plan(&doc, extrude(outline, "", Cut)).unwrap();
        near(
            reviewed.combination.unwrap().changed_volume_m3 * 1e9,
            area * 15.,
        );
        apply(&mut doc, &mut history, extrude(outline, "", Cut));
        // Up from XY past the old limit of 1 m; down from the plane at 40 mm.
        let heights: &[f64] = if outline == "bore_low" {
            &[1., 15., 2500.]
        } else {
            &[1., 15., 39.]
        };
        for height in heights {
            let part = set(&doc, &format!("{height} mm"));
            near(mass(&part).volume_m3 * 1e9, (1200. - area) * height);
        }
    }
}

#[test]
fn a_cut_through_all_takes_no_length() {
    let mut doc = fixture();
    let mut history = DocumentHistory::default();
    apply(
        &mut doc,
        &mut history,
        extrude("block_low", "15 mm", NewBody),
    );
    for mode in [NewBody, Join] {
        let error = plan(&doc, extrude("bore_low", "", mode)).unwrap_err();
        assert!(error.to_string().contains("through_all is for a cut"));
    }
    let mut both = extrude("bore_low", "5 mm", Cut);
    if let FeatureEdit::CreateExtrude { through_all, .. } = &mut both {
        *through_all = true;
    }
    assert!(plan(&doc, both)
        .unwrap_err()
        .to_string()
        .contains("replaces"));
    // From the top face down.
    let reviewed = plan(&doc, extrude("bore_mid", "", Cut)).unwrap();
    near(
        reviewed.combination.unwrap().changed_volume_m3 * 1e9,
        25. * PI * 15.,
    );
}

fn reversed(mut edit: FeatureEdit) -> FeatureEdit {
    if let FeatureEdit::CreateExtrude { reversed, .. } = &mut edit {
        *reversed = true;
    }
    edit
}

#[test]
fn reversed_extrusions_run_the_other_way_and_stay_reversed() {
    let mut doc = fixture();
    let mut history = DocumentHistory::default();
    // From the plane at 15 mm down to 5 mm, then a boss from XY down to -4 mm
    // cannot touch it, but one from the plane at 40 mm down to 15 mm can.
    apply(
        &mut doc,
        &mut history,
        reversed(extrude("block_mid", "10 mm", NewBody)),
    );
    let measured = mass(&doc);
    near(measured.volume_m3 * 1e9, 4800.);
    near(measured.center_of_mass[2] * 1e3, 10.);
    let apart = plan(&doc, reversed(extrude("block_low", "4 mm", Join))).unwrap_err();
    assert!(apart.to_string().contains("not one solid"), "{apart}");
    apply(
        &mut doc,
        &mut history,
        reversed(extrude("block_top", "25 mm", Join)),
    );
    let (joined, top) = (mass(&doc), 30. * 26. * 25.);
    near(joined.volume_m3 * 1e9, 4800. + top);
    near(
        joined.center_of_mass[2] * 1e3,
        (4800. * 10. + top * 27.5) / (4800. + top),
    );

    // A cut from the plane at 15 mm runs down; reversed, up through the rest.
    for (length, height) in [("6 mm", 6.), ("", 25.)] {
        let cut = plan(&doc, reversed(extrude("bore_mid", length, Cut))).unwrap();
        near(
            cut.combination.unwrap().changed_volume_m3 * 1e9,
            25. * PI * height,
        );
    }
    apply(
        &mut doc,
        &mut history,
        reversed(extrude("bore_mid", "", Cut)),
    );
    let volume = 4800. + top - 25. * PI * 25.;
    let measured = mass(&doc);
    near(measured.volume_m3 * 1e9, volume);
    near(
        measured.center_of_mass[2] * 1e3,
        (4800. * 10. + (top - 25. * PI * 25.) * 27.5) / volume,
    );

    // Editing the length keeps the direction, and so does the saved file.
    let revision = feature_tree(&doc).unwrap().revision;
    let edit = FeatureEdit::SetExpression {
        id: "feature:block_mid_add".into(),
        field: "length_expr".into(),
        expr: "mid_height - 3 mm".into(),
    };
    apply_feature_edit_with_kernel(
        &mut doc,
        &revision,
        edit,
        &mut history,
        &OcctGeometryKernel::new(),
    )
    .unwrap();
    near(mass(&doc).volume_m3 * 1e9, volume + 480. * 2.);
    let folder = std::env::temp_dir().join(format!("musubicad-reversed-{}", std::process::id()));
    let path = folder.join("part.ocad.d");
    opencad_file::write_ocad(&path, &doc).unwrap();
    let read = opencad_file::read_ocad(&path);
    let text = std::fs::read_to_string(path.join("graph/features.json"));
    std::fs::remove_dir_all(&folder).unwrap();
    let (read, text) = (read.unwrap(), text.unwrap());
    assert_eq!(document_design_state(&read), document_design_state(&doc));
    assert!(text.contains("\"reversed\"") && text.contains("\"reversed_through_all\""));
    near(mass(&read).volume_m3 * 1e9, volume + 480. * 2.);
}

#[test]
fn reversed_extents_are_refused_where_they_mean_nothing() {
    use opencad_feature::{ExtrudeFeature, FeatureDefinition, HoleFeature};
    use opencad_geometry::ExtrudeExtent;
    let scope = Default::default();
    let extrude = |extent| ExtrudeFeature::boss("feature:s", "p", extent);
    let length = opencad_core::Length::from_meters(0.01);
    let valid = |definition: FeatureDefinition| definition.validate_values(&scope).is_ok();
    assert!(valid(FeatureDefinition::Extrude(extrude(
        ExtrudeExtent::Reversed { length }
    ))));
    assert!(!valid(FeatureDefinition::Extrude(extrude(
        ExtrudeExtent::ReversedThroughAll
    ))));
    let zero = opencad_core::Length::from_meters(0.);
    assert!(!valid(FeatureDefinition::Extrude(extrude(
        ExtrudeExtent::Reversed { length: zero }
    ))));
    for depth in [
        ExtrudeExtent::Reversed { length },
        ExtrudeExtent::ReversedThroughAll,
    ] {
        let hole = HoleFeature::through("feature:s", "p", depth, "feature:b");
        assert!(!valid(FeatureDefinition::Hole(hole)));
    }
}

fn both_sides(mut edit: FeatureEdit) -> FeatureEdit {
    if let FeatureEdit::CreateExtrude { symmetric, .. } = &mut edit {
        *symmetric = true;
    }
    edit
}

#[test]
fn symmetric_extrusions_keep_both_sides_when_a_length_drives_them() {
    let mut doc = fixture();
    let mut history = DocumentHistory::default();
    // 10 mm to each side of the plane at 15 mm.
    apply(
        &mut doc,
        &mut history,
        both_sides(extrude("block_mid", "10 mm", NewBody)),
    );
    let measured = mass(&doc);
    near(measured.volume_m3 * 1e9, 480. * 20.);
    near(measured.center_of_mass[2] * 1e3, 15.);

    // From 15 mm to 65 mm around the plane at 40 mm; 10 mm of it is in the block.
    let join = plan(&doc, both_sides(extrude("block_top", "25 mm", Join))).unwrap();
    near(
        join.combination.unwrap().changed_volume_m3 * 1e9,
        780. * 50. - 480. * 10.,
    );
    apply(
        &mut doc,
        &mut history,
        both_sides(extrude("bore_mid", "4 mm", Cut)),
    );
    let bored = 480. * 20. - 25. * PI * 8.;
    let measured = mass(&doc);
    near(measured.volume_m3 * 1e9, bored);
    near(measured.center_of_mass[2] * 1e3, 15.);

    // The tree offers the length, an edit keeps both sides, and so does the file.
    let tree = feature_tree(&doc).unwrap();
    let edit = FeatureEdit::SetExpression {
        id: "feature:block_mid_add".into(),
        field: "length_expr".into(),
        expr: "mid_height - 3 mm".into(),
    };
    apply_feature_edit_with_kernel(
        &mut doc,
        &tree.revision,
        edit,
        &mut history,
        &OcctGeometryKernel::new(),
    )
    .unwrap();
    near(mass(&doc).volume_m3 * 1e9, bored + 480. * 4.);
    near(mass(&doc).center_of_mass[2] * 1e3, 15.);
    let folder = std::env::temp_dir().join(format!("musubicad-symmetric-{}", std::process::id()));
    let path = folder.join("part.ocad.d");
    opencad_file::write_ocad(&path, &doc).unwrap();
    let read = opencad_file::read_ocad(&path);
    std::fs::remove_dir_all(&folder).unwrap();
    near(mass(&read.unwrap()).volume_m3 * 1e9, bored + 480. * 4.);

    for edit in [
        both_sides(reversed(extrude("bore_mid", "4 mm", Cut))),
        both_sides(reversed(extrude("bore_mid", "", Cut))),
    ] {
        let error = plan(&doc, edit).unwrap_err().to_string();
        assert!(error.contains("symmetric cannot be reversed"), "{error}");
    }
}

#[test]
fn an_evaluated_length_keeps_the_kind_of_extent() {
    use opencad_core::Length;
    use opencad_geometry::ExtrudeExtent::*;
    let (old, length) = (Length::from_meters(0.001), Length::from_meters(0.002));
    for (stored, evaluated) in [
        (Distance { length: old }, Distance { length }),
        (Reversed { length: old }, Reversed { length }),
        (Symmetric { length: old }, Symmetric { length }),
        (ThroughAll, Distance { length }),
    ] {
        assert_eq!(stored.with_length(length), evaluated);
    }
}

fn and_back(mut edit: FeatureEdit, length: &str) -> FeatureEdit {
    if let FeatureEdit::CreateExtrude {
        back_length_expr, ..
    } = &mut edit
    {
        *back_length_expr = length.into();
    }
    edit
}

#[test]
fn two_lengths_run_to_their_own_side_and_stay_editable() {
    let mut doc = fixture();
    let mut history = DocumentHistory::default();
    // From the plane at 15 mm: 10 mm up and 4 mm down.
    let block = and_back(extrude("block_mid", "10 mm", NewBody), "mid_height - 11 mm");
    apply(&mut doc, &mut history, block);
    let measured = mass(&doc);
    near(measured.volume_m3 * 1e9, 480. * 14.);
    near(measured.center_of_mass[2] * 1e3, 18.);

    // The second length follows its parameter.
    let mut taller = doc.clone();
    let patch = DesignPatch::new(vec![PatchOperation::SetParameter {
        id: "param:mid_height".into(),
        expr: "16 mm".into(),
    }]);
    apply_patch_to_document(&mut taller, &patch).unwrap();
    near(mass(&taller).volume_m3 * 1e9, 480. * 15.);

    // From 20 mm to 45 mm around the plane at 40 mm; 5 mm of it is in the block.
    let boss = and_back(extrude("block_top", "5 mm", Join), "20 mm");
    let joined = plan(&doc, boss.clone()).unwrap();
    near(
        joined.combination.unwrap().changed_volume_m3 * 1e9,
        780. * 25. - 480. * 5.,
    );
    apply(&mut doc, &mut history, boss);
    // A cut from a datum plane runs down: 2 mm down and 3 mm up from 15 mm.
    let pocket = and_back(extrude("bore_mid", "2 mm", Cut), "3 mm");
    apply(&mut doc, &mut history, pocket);
    let (low, top, bore) = (480. * 9., 780. * 25., 25. * PI * 5.);
    let measured = mass(&doc);
    near(measured.volume_m3 * 1e9, low + top - bore);
    near(
        measured.center_of_mass[2] * 1e3,
        (low * 15.5 + top * 32.5 - bore * 15.5) / (low + top - bore),
    );

    // Both lengths can be edited, and the file keeps them.
    let tree = feature_tree(&doc).unwrap();
    let row = tree.rows.iter().find(|r| r.id == "feature:block_mid_add");
    let fields: Vec<_> = row.unwrap().fields.iter().collect();
    assert_eq!(
        fields
            .iter()
            .map(|f| (&*f.field, &*f.expr))
            .collect::<Vec<_>>(),
        [
            ("length_expr", "10 mm"),
            ("back_length_expr", "mid_height - 11 mm")
        ]
    );
    let edit = FeatureEdit::SetExpression {
        id: "feature:block_mid_add".into(),
        field: "back_length_expr".into(),
        expr: "6 mm".into(),
    };
    apply(&mut doc, &mut history, edit);
    near(mass(&doc).volume_m3 * 1e9, low + top - bore + 480. * 2.);
    let folder = std::env::temp_dir().join(format!("musubicad-two-sided-{}", std::process::id()));
    let path = folder.join("part.ocad.d");
    opencad_file::write_ocad(&path, &doc).unwrap();
    let read = opencad_file::read_ocad(&path);
    let text = std::fs::read_to_string(path.join("graph/features.json"));
    std::fs::remove_dir_all(&folder).unwrap();
    let read = read.unwrap();
    assert_eq!(document_design_state(&read), document_design_state(&doc));
    assert!(text.unwrap().contains("\"two_sided\""));
    near(mass(&read).volume_m3 * 1e9, low + top - bore + 480. * 2.);

    for edit in [
        and_back(reversed(extrude("bore_mid", "4 mm", Cut)), "2 mm"),
        and_back(both_sides(extrude("bore_mid", "4 mm", Cut)), "2 mm"),
        and_back(extrude("bore_mid", "", Cut), "2 mm"),
    ] {
        let error = plan(&doc, edit).unwrap_err().to_string();
        assert!(error.contains("back_length_expr needs"), "{error}");
    }
    for wrong in ["0 mm", "-2 mm", "3", "absent"] {
        assert!(plan(&doc, and_back(extrude("bore_mid", "4 mm", Cut), wrong)).is_err());
    }
}

#[test]
fn two_sided_extents_are_checked_and_drive_only_extrusions() {
    use opencad_core::Length;
    use opencad_feature::{ExtrudeFeature, FeatureDefinition, HoleFeature};
    use opencad_geometry::ExtrudeExtent;
    let extent = |up: f64, down: f64| ExtrudeExtent::TwoSided {
        length: Length::from_meters(up),
        back_length: Length::from_meters(down),
        back_length_expr: None,
    };
    let valid = |d: FeatureDefinition| d.validate_values(&Default::default()).is_ok();
    let extrude =
        |extent| FeatureDefinition::Extrude(ExtrudeFeature::boss("feature:s", "p", extent));
    assert!(valid(extrude(extent(0.01, 0.004))));
    assert!(!valid(extrude(extent(0.01, 0.))));
    assert!(!valid(extrude(extent(0., 0.004))));
    let hole = HoleFeature::through("feature:s", "p", extent(0.01, 0.004), "feature:b");
    assert!(!valid(FeatureDefinition::Hole(hole)));
    assert_eq!(
        extent(0.01, 0.004).with_length(Length::from_meters(0.02)),
        extent(0.02, 0.004)
    );
    let forward = extent(0.01, 0.004).forward([0., 0., 1.]);
    assert_eq!(forward.direction, [0., 0., 1.]);
    assert_eq!(forward.shift_m, [0., 0., -0.004]);

    // Other extents have no second length to set.
    let mut doc = fixture();
    let edit = plan(&doc, self::extrude("block_low", "5 mm", NewBody)).unwrap();
    apply_patch_to_document(&mut doc, &edit.patch).unwrap();
    let patch = DesignPatch::new(vec![PatchOperation::SetFeatureExpr {
        feature_id: "feature:block_low_add".into(),
        field: "back_length_expr".into(),
        expr: "2 mm".into(),
    }]);
    let error = apply_patch_to_document(&mut doc, &patch).unwrap_err();
    assert!(error.to_string().contains("two_sided"), "{error}");
}

#[test]
fn a_cut_through_all_runs_to_both_sides_and_follows_the_body() {
    let mut doc = fixture();
    let mut history = DocumentHistory::default();
    apply(
        &mut doc,
        &mut history,
        extrude("block_low", "mid_height", NewBody),
    );
    // The boss reaches from the block to 5 mm above the plane at 40 mm.
    apply(
        &mut doc,
        &mut history,
        and_back(extrude("block_top", "5 mm", Join), "25 mm"),
    );
    let solid = 1200. * 15. + 780. * 30.;
    near(mass(&doc).volume_m3 * 1e9, solid);
    // One way from the plane at 15 mm leaves the other part whole.
    let removed = |edit| {
        let plan = plan(&doc, edit).unwrap();
        plan.combination.unwrap().changed_volume_m3 * 1e9
    };
    near(removed(extrude("bore_mid", "", Cut)), 25. * PI * 15.);
    near(
        removed(reversed(extrude("bore_mid", "", Cut))),
        25. * PI * 30.,
    );
    let through = both_sides(extrude("bore_mid", "", Cut));
    near(removed(through.clone()), 25. * PI * 45.);
    apply(&mut doc, &mut history, through);
    near(mass(&doc).volume_m3 * 1e9, solid - 25. * PI * 45.);

    // Longer than the old limit of 1 m, upwards.
    let grown = |doc: &OcadDocument, length: &str| {
        let mut doc = doc.clone();
        let patch = DesignPatch::new(vec![PatchOperation::SetFeatureExpr {
            feature_id: "feature:block_top_add".into(),
            field: "length_expr".into(),
            expr: length.into(),
        }]);
        apply_patch_to_document(&mut doc, &patch).unwrap();
        doc
    };
    near(
        mass(&grown(&doc, "2500 mm")).volume_m3 * 1e9,
        1200. * 15. + 780. * 2525. - 25. * PI * 2540.,
    );

    let folder = std::env::temp_dir().join(format!("musubicad-through-{}", std::process::id()));
    let path = folder.join("part.ocad.d");
    opencad_file::write_ocad(&path, &doc).unwrap();
    let read = opencad_file::read_ocad(&path);
    let text = std::fs::read_to_string(path.join("graph/features.json"));
    std::fs::remove_dir_all(&folder).unwrap();
    assert_eq!(
        document_design_state(&read.unwrap()),
        document_design_state(&doc)
    );
    assert!(text.unwrap().contains("\"through_all_both_sides\""));

    for mode in [NewBody, Join] {
        assert!(plan(&doc, both_sides(extrude("bore_low", "", mode))).is_err());
    }
}

#[test]
fn through_all_to_both_sides_is_only_for_cuts() {
    use opencad_feature::{ExtrudeFeature, FeatureDefinition, HoleFeature};
    use opencad_geometry::{ExtrudeExtent::ThroughAllBothSides, ExtrudeOperation};
    let mut cut = ExtrudeFeature::boss("feature:s", "p", ThroughAllBothSides);
    let valid = |d: FeatureDefinition| d.validate_values(&Default::default()).is_ok();
    assert!(!valid(FeatureDefinition::Extrude(cut.clone())));
    cut.operation = ExtrudeOperation::Cut;
    assert!(valid(FeatureDefinition::Extrude(cut.clone())));
    cut.length_expr = Some("4 mm".into());
    assert!(!valid(FeatureDefinition::Extrude(cut)));
    let hole = HoleFeature::through("feature:s", "p", ThroughAllBothSides, "feature:b");
    assert!(!valid(FeatureDefinition::Hole(hole)));
}

#[test]
fn an_existing_extrusion_can_change_its_direction_and_extent() {
    let mut doc = fixture();
    let mut history = DocumentHistory::default();
    let edits = [
        extrude("block_low", "mid_height", NewBody),
        reversed(extrude("block_top", "25 mm", Join)),
        extrude("bore_mid", "4 mm", Cut),
    ];
    for edit in edits {
        apply(&mut doc, &mut history, edit);
    }
    let sides = |doc: &OcadDocument, id: &str| {
        let tree = feature_tree(doc).unwrap();
        tree.rows.into_iter().find(|r| r.id == id).unwrap().extent
    };
    let set = |id: &str, extent: ExtrudeSides| FeatureEdit::SetExtent {
        id: id.into(),
        extent,
    };
    let change = |doc: &OcadDocument, edit: FeatureEdit| {
        let revision = feature_tree(doc).unwrap().revision;
        plan_feature_edit_with_kernel(doc, &revision, edit, &OcctGeometryKernel::new())
    };
    let send = |doc: &mut OcadDocument, history: &mut DocumentHistory, edit: FeatureEdit| {
        let revision = feature_tree(doc).unwrap().revision;
        apply_feature_edit_with_kernel(doc, &revision, edit, history, &OcctGeometryKernel::new())
            .unwrap();
    };
    let (cut, boss) = ("feature:bore_mid_cut", "feature:block_top_add");
    let of = |length: &str| ExtrudeSides {
        length_expr: length.into(),
        ..ExtrudeSides::default()
    };
    let through = |reversed, symmetric| ExtrudeSides {
        through_all: true,
        reversed,
        symmetric,
        ..ExtrudeSides::default()
    };
    let solid = 1200. * 15. + 780. * 25.;
    let area = 25. * PI;
    assert_eq!(sides(&doc, cut), Some(of("4 mm")));
    assert_eq!(sides(&doc, "feature:block_low"), None);
    let start = document_design_state(&doc);

    // Every kind of extent, from every other one, and back in the tree.
    for (extent, depth) in [
        (through(false, true), 40.),
        (
            ExtrudeSides {
                reversed: true,
                ..of("6 mm")
            },
            6.,
        ),
        (through(false, false), 15.),
        (
            ExtrudeSides {
                back_length_expr: "3 mm".into(),
                ..of("mid_height - 5 mm")
            },
            13.,
        ),
        (through(true, false), 25.),
        (
            ExtrudeSides {
                symmetric: true,
                ..of("6 mm")
            },
            12.,
        ),
        (of("4 mm"), 4.),
    ] {
        send(&mut doc, &mut history, set(cut, extent.clone()));
        near(mass(&doc).volume_m3 * 1e9, solid - area * depth);
        assert_eq!(sides(&doc, cut), Some(extent.clone()));
        let again = change(&doc, set(cut, extent)).unwrap();
        assert!(again.evidence.no_op);
    }
    assert_eq!(document_design_state(&doc), start);

    // An earlier extrusion changes under the later cut.
    let taller = ExtrudeSides {
        back_length_expr: "25 mm".into(),
        ..of("5 mm")
    };
    let plan = change(&doc, set(boss, taller)).unwrap();
    near(
        plan.evidence.volume_m3.unwrap() * 1e9,
        solid + 780. * 5. - area * 4.,
    );
    // Turned round, the boss no longer touches the block.
    assert!(change(&doc, set(boss, of("25 mm"))).is_err());
    let reason = |edit| change(&doc, edit).unwrap_err().to_string();
    assert!(reason(set(boss, through(false, false))).contains("through_all is for a cut"));
    assert!(reason(set("feature:block_low", of("5 mm"))).contains("for extrusions and holes"));
    assert!(reason(set(cut, through(true, true))).contains("cannot be reversed"));
    assert!(change(&doc, set(cut, of("5"))).is_err());

    // A cut that would only meet air is refused.
    let mut block = fixture();
    let edits = [
        extrude("block_low", "mid_height", NewBody),
        extrude("bore_mid", "4 mm", Cut),
    ];
    for edit in edits {
        apply(&mut block, &mut history, edit);
    }
    let up = ExtrudeSides {
        reversed: true,
        ..of("4 mm")
    };
    let error = change(&block, set(cut, up)).unwrap_err().to_string();
    assert!(error.contains("would not change the body"), "{error}");
}
