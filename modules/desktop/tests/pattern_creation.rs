//! ADR-122 independent physical, source, refusal and file/history acceptance
//! (integration test: requires OCCT).
use opencad_ai::{DesignPatch, PatchOperation};
use opencad_core::{DocumentId, DocumentMetadata};
use opencad_desktop::{editor::*, pattern_creation::*};
use opencad_feature::{FeatureDefinition, FeatureRegistry};
use opencad_file::{apply_patch_to_document, document_design_state, DocumentHistory, OcadDocument};
use opencad_geometry::{GeometryKernel, MassProperties, MockGeometryKernel};
use opencad_kernel_occt::OcctGeometryKernel;
use serde_json::Value;
use std::f64::consts::PI;
use PatternDirection::{MinusX, MinusZ, PlusX, PlusY, PlusZ};
use PatternMode::{Cut, Join};

/// Plate 60 x 40 x 8 mm; pin radius 3 mm at (18, 14), 12 mm long from z = 0.
const PLATE: [f64; 3] = [60., 40., 8.];
const PIN: [f64; 2] = [18., 14.];
const PIN_AREA: f64 = 9. * PI;

fn fixture() -> OcadDocument {
    let mut doc = OcadDocument::new(DocumentMetadata::new(
        DocumentId::new("doc:native_pattern_stock").unwrap(),
        "Stock",
    ));
    let patch: DesignPatch = serde_json::from_str(include_str!(
        "../../../examples/agent/create_native_pattern_stock_patch.json"
    ))
    .unwrap();
    apply_patch_to_document(&mut doc, &patch).unwrap();
    doc
}

fn intent(doc: &OcadDocument) -> PatternCreate {
    let recipe: Value = serde_json::from_str(include_str!(
        "../../../examples/agent/create_native_pattern.json"
    ))
    .unwrap();
    let mut create: PatternCreate = serde_json::from_value(recipe["create"].clone()).unwrap();
    create.revision = feature_tree(doc).unwrap().revision;
    create
}

fn row(direction: PatternDirection, spacing: &str) -> PatternLayout {
    PatternLayout::Linear {
        direction,
        spacing: spacing.into(),
    }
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

fn plan(doc: &OcadDocument, create: &PatternCreate) -> opencad_core::Result<PatternCreatePlan> {
    plan_pattern_create_with_kernel(doc, create, &OcctGeometryKernel::new())
}

fn create(doc: &mut OcadDocument, create: &PatternCreate) -> FeatureEditResult {
    let mut history = DocumentHistory::default();
    apply_pattern_create_with_kernel(doc, create, &mut history, &OcctGeometryKernel::new()).unwrap()
}

/// Volume and centroid in mm of the plate with holes, or with 4 mm pin ends on top.
fn expected(mode: PatternMode, places: &[[f64; 2]]) -> (f64, [f64; 3]) {
    let (part, z) = match mode {
        Cut => (-PIN_AREA * 8., 4.),
        Join => (PIN_AREA * 4., 10.),
    };
    let plate: f64 = PLATE.iter().product();
    let volume = plate + part * places.len() as f64;
    let mut moment = PLATE.map(|side| plate * side / 2.);
    for [x, y] in places {
        for (m, c) in moment.iter_mut().zip([*x, *y, z]) {
            *m += part * c;
        }
    }
    (volume, moment.map(|m| m / volume))
}

fn check(doc: &OcadDocument, mode: PatternMode, places: &[[f64; 2]]) {
    let (volume, center) = expected(mode, places);
    let actual = mass(doc);
    assert!(
        (actual.volume_m3 * 1e9 - volume).abs() < 1e-5,
        "{} instead of {volume}",
        actual.volume_m3 * 1e9
    );
    for (a, b) in actual.center_of_mass.iter().zip(center) {
        assert!((a * 1e3 - b).abs() < 1e-6, "{:?}", actual.center_of_mass);
    }
}

#[test]
fn rows_and_rings_match_independent_volumes_and_centres() {
    let base = fixture();
    let state = pattern_creation_state_with_kernel(&base, &OcctGeometryKernel::new()).unwrap();
    assert_eq!(state.choices.len(), 1);
    let choice = &state.choices[0];
    assert_eq!(
        (&*choice.source_feature, &*choice.target_feature),
        ("feature:pin", "feature:plate")
    );
    assert!((choice.source_volume_m3 * 1e9 - PIN_AREA * 12.).abs() < 1e-6);
    for (a, b) in choice.axis_origin_m.iter().zip([0.03, 0.02, 0.]) {
        assert!((a - b).abs() < 1e-9);
    }
    let along = |dx: f64, dy: f64, n: usize| -> Vec<[f64; 2]> {
        (0..n)
            .map(|i| [PIN[0] + dx * i as f64, PIN[1] + dy * i as f64])
            .collect()
    };
    let ring = |n: usize| -> Vec<[f64; 2]> {
        (0..n)
            .map(|i| {
                let (sin, cos) = (2. * PI * i as f64 / n as f64).sin_cos();
                let (x, y) = (PIN[0] - 30., PIN[1] - 20.);
                [30. + cos * x - sin * y, 20. + sin * x + cos * y]
            })
            .collect()
    };
    for (layout, places) in [
        (row(PlusX, "hole_pitch"), along(20., 0., 2)),
        (row(MinusX, "10 mm"), along(-10., 0., 2)),
        (row(PlusY, "1 cm"), along(0., 10., 3)),
        (row(PlusX, "6.1 mm"), along(6.1, 0., 6)),
        (PatternLayout::Circular {}, ring(4)),
        (PatternLayout::Circular {}, ring(5)),
    ] {
        for mode in [Cut, Join] {
            let mut doc = base.clone();
            let request = PatternCreate {
                mode,
                layout: layout.clone(),
                count: places.len() as u32,
                ..intent(&doc)
            };
            let reviewed = plan(&doc, &request).unwrap();
            assert_eq!(document_design_state(&doc), document_design_state(&base));
            for (center, place) in reviewed.copy_centers_m.iter().zip(&places) {
                assert!((0..2).all(|i| (center[i] * 1e3 - place[i]).abs() < 1e-5));
            }
            let each = PIN_AREA * if mode == Cut { 8. } else { 4. };
            assert!((reviewed.volume_per_copy_m3 * 1e9 - each).abs() < 1e-5);
            create(&mut doc, &request);
            check(&doc, mode, &places);
        }
    }
}

#[test]
fn only_one_live_feature_is_appended() {
    let mut doc = fixture();
    let before = doc.clone();
    let request = intent(&doc);
    create(&mut doc, &request);
    assert_eq!(doc.feature_nodes.len(), before.feature_nodes.len() + 1);
    assert_eq!(doc.sketches, before.sketches);
    assert_eq!(doc.semantic_refs, before.semantic_refs);
    let node = doc
        .feature_nodes
        .iter()
        .find(|n| n.id == "feature:pattern_1")
        .unwrap();
    let FeatureDefinition::LinearPattern(def) = &node.definition else {
        panic!("{node:?}")
    };
    assert_eq!(def.spacing_expr.as_deref(), Some("hole_pitch"));
    // The spacing parameter stays live.
    let patch = DesignPatch::new(vec![PatchOperation::SetParameter {
        id: "param:hole_pitch".into(),
        expr: "25 mm".into(),
    }]);
    apply_patch_to_document(&mut doc, &patch).unwrap();
    check(&doc, Cut, &[PIN, [43., 14.]]);
}

#[test]
fn bad_requests_refuse_without_changes() {
    let base = fixture();
    let good = intent(&base);
    let with = |edit: &dyn Fn(&mut PatternCreate)| {
        let mut request = good.clone();
        edit(&mut request);
        request
    };
    let layout = |mode, layout: PatternLayout, count| {
        with(&|r| {
            r.mode = mode;
            r.layout = layout.clone();
            r.count = count;
        })
    };
    let mut cases = vec![
        with(&|r| r.document_id = "doc:foreign".into()),
        with(&|r| r.revision = "stale".into()),
        with(&|r| r.name = " ".into()),
        with(&|r| r.source_feature = "feature:plate".into()),
        with(&|r| r.target_feature = "feature:pin".into()),
        with(&|r| r.source_feature = "feature:missing".into()),
        with(&|r| r.count = 0),
        with(&|r| r.count = 1),
        with(&|r| r.count = MAX_PATTERN_COUNT + 1),
        // Third hole crosses the plate edge; the next one misses entirely.
        layout(Cut, row(PlusX, "hole_pitch"), 3),
        layout(Join, row(PlusX, "hole_pitch"), 3),
        layout(Cut, row(PlusX, "100 mm"), 2),
        layout(Join, row(PlusX, "100 mm"), 2),
        // Overlapping, touching and coincident copies.
        layout(Cut, row(PlusX, "5.9 mm"), 3),
        layout(Join, row(PlusX, "5.9 mm"), 3),
        layout(Cut, row(PlusX, "6 mm"), 2),
        layout(Join, row(PlusX, "6 mm"), 2),
        layout(Cut, row(PlusZ, "2 mm"), 2),
        layout(Cut, row(MinusZ, "2 mm"), 2),
        layout(Cut, PatternLayout::Circular {}, 16),
    ];
    for spacing in ["20", "20 deg", "0 mm", "-20 mm", "missing", ""] {
        cases.push(layout(Cut, row(PlusX, spacing), 2));
    }
    for request in cases {
        let mut doc = base.clone();
        let mut history = DocumentHistory::default();
        let result = apply_pattern_create_with_kernel(
            &mut doc,
            &request,
            &mut history,
            &OcctGeometryKernel::new(),
        );
        assert!(result.is_err(), "{request:?}");
        assert_eq!(doc, base);
        assert_eq!(history, DocumentHistory::default());
    }
}

#[test]
fn only_unused_solids_are_offered() {
    let kernel = OcctGeometryKernel::new();
    let offers = |doc: &OcadDocument| {
        pattern_creation_state_with_kernel(doc, &kernel)
            .unwrap()
            .choices
            .len()
    };
    let mut used = fixture();
    assert_eq!(offers(&used), 1);
    let mut suppressed = used.clone();
    let patch = DesignPatch::new(vec![PatchOperation::SetFeatureSuppressed {
        id: "feature:pin".into(),
        suppressed: true,
    }]);
    apply_patch_to_document(&mut suppressed, &patch).unwrap();
    assert_eq!(offers(&suppressed), 0);
    let request = intent(&used);
    create(&mut used, &request);
    assert_eq!(offers(&used), 0);
    for name in [
        "native_hole_stock",
        "native_revolve_profile",
        "bracket_boss_join",
        "bracket_hole_ring",
    ] {
        let path = format!(
            "{}/../../examples/{name}.ocad.d",
            env!("CARGO_MANIFEST_DIR")
        );
        assert_eq!(
            offers(&opencad_file::read_ocad(&path).unwrap()),
            0,
            "{name}"
        );
    }
    // Without real booleans the synthetic kernel must not certify anything.
    let base = fixture();
    let mock = MockGeometryKernel::with_analytic_primitives();
    assert!(plan_pattern_create_with_kernel(&base, &intent(&base), &mock).is_err());
}

#[test]
fn packed_and_expanded_files_review_read_only_and_undo_exactly() {
    let root = tempfile::tempdir().unwrap();
    for name in ["part.ocad", "part.ocad.d"] {
        let path = root.path().join(name);
        let bytes = || {
            std::fs::read(if name.ends_with(".d") {
                path.join("checksums.json")
            } else {
                path.clone()
            })
            .unwrap()
        };
        let text = path.to_str().unwrap();
        let state = |text: &str| document_design_state(&opencad_file::read_ocad(text).unwrap());
        opencad_file::write_ocad(text, &fixture()).unwrap();
        let read = opencad_file::read_ocad(text).unwrap();
        let create = intent(&read);
        let saved = bytes();
        plan_document_pattern_create(text, &create).unwrap();
        assert_eq!(bytes(), saved);
        let result = apply_document_pattern_create(text, &create, None).unwrap();
        let applied = opencad_file::read_ocad(text).unwrap();
        assert!(
            apply_document_pattern_create(text, &create, Some(result.history.history.clone()))
                .is_err(),
            "a stale request cannot be replayed"
        );
        assert_eq!(opencad_file::read_ocad(text).unwrap(), applied);
        let undone =
            opencad_desktop::undo_document_with_history(text, result.history.history).unwrap();
        assert_eq!(state(text), document_design_state(&read));
        opencad_desktop::redo_document_with_history(text, undone.history).unwrap();
        assert_eq!(state(text), document_design_state(&applied));
    }
}

#[test]
fn a_made_pattern_can_change_its_count() {
    let kernel = OcctGeometryKernel::new();
    let set = |doc: &mut OcadDocument, id: &str, count: u32| {
        let revision = feature_tree(doc).unwrap().revision;
        let id = id.into();
        let edit = FeatureEdit::SetCount { id, count };
        let history = &mut DocumentHistory::default();
        apply_feature_edit_with_kernel(doc, &revision, edit, history, &kernel)
    };
    let offered = |doc: &OcadDocument, id: &str| {
        let tree = feature_tree(doc).unwrap();
        tree.rows.into_iter().find(|r| r.id == id).unwrap().count
    };
    let pattern = "feature:pattern_1";
    for mode in [Cut, Join] {
        // A row: 7 mm apart, and at most 6 fit in front of the edge.
        let mut doc = fixture();
        let request = PatternCreate {
            mode,
            layout: row(PlusX, "7 mm"),
            count: 2,
            ..intent(&doc)
        };
        create(&mut doc, &request);
        assert_eq!(offered(&doc, pattern), Some(2));
        assert_eq!(offered(&doc, "feature:plate"), None);
        for count in [5, 3, 6] {
            set(&mut doc, pattern, count).unwrap();
            let places: Vec<_> = (0..count)
                .map(|i| [PIN[0] + 7. * f64::from(i), PIN[1]])
                .collect();
            check(&doc, mode, &places);
            assert_eq!(offered(&doc, pattern), Some(count));
            assert!(set(&mut doc, pattern, count).unwrap().evidence.no_op);
        }
        let state = document_design_state(&doc);
        for count in [0, 1, 7, 8, 9, MAX_PATTERN_COUNT + 1] {
            assert!(set(&mut doc, pattern, count).is_err(), "{count}");
        }
        assert!(set(&mut doc, "feature:plate", 3).is_err());
        assert_eq!(document_design_state(&doc), state);

        // A ring spreads its copies over the whole turn again.
        let mut doc = fixture();
        let request = PatternCreate {
            mode,
            layout: PatternLayout::Circular {},
            count: 4,
            ..intent(&doc)
        };
        create(&mut doc, &request);
        set(&mut doc, pattern, 6).unwrap();
        let places: Vec<_> = (0..6)
            .map(|i| {
                let (sin, cos) = (PI * f64::from(i) / 3.).sin_cos();
                let (x, y) = (PIN[0] - 30., PIN[1] - 20.);
                [30. + cos * x - sin * y, 20. + sin * x + cos * y]
            })
            .collect();
        check(&doc, mode, &places);
        let error = set(&mut doc, pattern, 16).unwrap_err().to_string();
        // Sixteen holes meet and cut the middle out; sixteen pins only meet.
        let reason = match mode {
            Cut => "separate pieces",
            Join => "meets another copy",
        };
        assert!(error.contains(reason), "{error}");
    }

    // A pattern in the middle of a stored part, with features after it.
    let example = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../examples/robot_joint_actuator.ocad.d"
    );
    let mut doc = opencad_file::read_ocad(example).unwrap();
    assert_eq!(offered(&doc, "feature:pcd_fasteners"), Some(8));
    let before = mass(&doc).volume_m3;
    set(&mut doc, "feature:pcd_fasteners", 6).unwrap();
    assert!(mass(&doc).volume_m3 > before);
}
