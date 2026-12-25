//! ADR-125 independent physical, source, refusal and file/history acceptance
//! (integration test: requires OCCT).
use opencad_ai::{DesignPatch, PatchOperation};
use opencad_core::{DocumentId, DocumentMetadata};
use opencad_desktop::{editor::*, sweep_creation::*};
use opencad_feature::FeatureRegistry;
use opencad_file::{apply_patch_to_document, document_design_state, DocumentHistory, OcadDocument};
use opencad_geometry::{GeometryKernel, MassProperties, MockGeometryKernel};
use opencad_kernel_occt::OcctGeometryKernel;
use serde_json::Value;
use std::f64::consts::PI;
use SweepMode::{Cut, Join, NewBody};

fn fixture() -> OcadDocument {
    let mut doc = OcadDocument::new(DocumentMetadata::new(
        DocumentId::new("doc:native_sweep_sketches").unwrap(),
        "Sketches",
    ));
    let patch: DesignPatch = serde_json::from_str(include_str!(
        "../../../examples/agent/create_native_sweep_sketches_patch.json"
    ))
    .unwrap();
    apply_patch_to_document(&mut doc, &patch).unwrap();
    doc
}

fn intent(doc: &OcadDocument) -> SweepCreate {
    let recipe: Value = serde_json::from_str(include_str!(
        "../../../examples/agent/create_native_sweep.json"
    ))
    .unwrap();
    let mut create: SweepCreate = serde_json::from_value(recipe["create"].clone()).unwrap();
    create.revision = feature_tree(doc).unwrap().revision;
    create
}

fn request(doc: &OcadDocument, outline: &str, path: &str, mode: SweepMode) -> SweepCreate {
    SweepCreate {
        sketch_feature: format!("feature:{outline}"),
        profile_ref: format!("sketch:{outline}/profile:outer"),
        path_sketch_feature: format!("feature:{path}"),
        mode,
        ..intent(doc)
    }
}

fn set(doc: &mut OcadDocument, id: &str, expr: &str) {
    let patch = DesignPatch::new(vec![PatchOperation::SetParameter {
        id: format!("param:{id}"),
        expr: expr.into(),
    }]);
    apply_patch_to_document(doc, &patch).unwrap();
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

fn plan(doc: &OcadDocument, create: &SweepCreate) -> opencad_core::Result<SweepCreatePlan> {
    plan_sweep_create_with_kernel(doc, create, &OcctGeometryKernel::new())
}

fn create(doc: &mut OcadDocument, create: &SweepCreate) -> FeatureEditResult {
    let mut history = DocumentHistory::default();
    apply_sweep_create_with_kernel(doc, create, &mut history, &OcctGeometryKernel::new()).unwrap()
}

fn assert_near(actual: f64, wanted: f64) {
    assert!(
        (actual - wanted).abs() <= wanted.abs() * 1e-7 + 1e-6,
        "{actual} instead of {wanted}"
    );
}

/// Straight runs of 30 mm and 25 mm around a quarter bend of radius 20 mm.
fn along(bend_mm: f64) -> f64 {
    55. + PI / 2. * bend_mm
}

#[test]
fn round_and_offset_sections_match_pappus_and_their_center() {
    let base = fixture();
    let mut pipe = base.clone();
    let asked = request(&base, "pipe", "path", NewBody);
    let reviewed = plan(&base, &asked).unwrap();
    assert_near(reviewed.volume_m3 * 1e9, 25. * PI * along(20.));
    assert_near(reviewed.choice.length_m * 1e3, along(20.));
    for (got, want) in [
        (reviewed.choice.start_m, [0., 0., 0.]),
        (reviewed.choice.end_m, [45., 0., 50.]),
    ] {
        for i in 0..3 {
            assert!((got[i] * 1e3 - want[i]).abs() < 1e-6, "{got:?}");
        }
    }
    create(&mut pipe, &asked);
    let measured = mass(&pipe);
    assert_near(measured.volume_m3 * 1e9, 25. * PI * along(20.));
    // By hand: the runs are centred at x = 0 and 32.5, z = 15 and 50. The bend is
    // a torus piece about (20, 30): its centre is (R + r^2 / 4R) * 2 / pi away.
    let (bend, reach) = (PI / 2. * 20., (20. + 25. / 80.) * 2. / PI);
    for (axis, want) in [
        (0, 25. * 32.5 + bend * (20. - reach)),
        (1, 0.),
        (2, 30. * 15. + 25. * 50. + bend * (30. + reach)),
    ] {
        assert_near(measured.center_of_mass[axis] * 1e3, want / along(20.));
    }
    // The rail runs 6 mm inside the bend, so its bend is shorter.
    let rail = plan(&base, &request(&base, "rail", "path", NewBody)).unwrap();
    assert_near(rail.volume_m3 * 1e9, 24. * along(14.));
}

#[test]
fn a_sweep_can_be_cut_from_and_joined_to_the_body() {
    let mut doc = fixture();
    let asked = request(&doc, "pipe", "path", NewBody);
    create(&mut doc, &asked);
    let asked = request(&doc, "bore", "path", Cut);
    let reviewed = plan(&doc, &asked).unwrap();
    assert_near(reviewed.changed_volume_m3 * 1e9, 9. * PI * along(20.));
    create(&mut doc, &asked);
    assert_near(mass(&doc).volume_m3 * 1e9, 16. * PI * along(20.));
    // Doing it again would change nothing.
    let again = plan(&doc, &request(&doc, "bore", "path", Cut)).unwrap_err();
    assert!(again.to_string().contains("not change the body"), "{again}");
    let before = mass(&doc).volume_m3;
    let asked = request(&doc, "rail", "path", Join);
    let reviewed = plan(&doc, &asked).unwrap();
    assert!(reviewed.changed_volume_m3 < reviewed.sweep_volume_m3);
    create(&mut doc, &asked);
    let after = mass(&doc).volume_m3;
    assert!((after - before - reviewed.changed_volume_m3).abs() < 1e-15);
    // Parameters keep driving the finished part.
    set(&mut doc, "bore_radius", "2 mm");
    assert_near((mass(&doc).volume_m3 - after) * 1e9, 5. * PI * along(20.));
}

#[test]
fn only_one_live_feature_is_appended() {
    let mut doc = fixture();
    let before = doc.clone();
    let asked = request(&doc, "pipe", "path", NewBody);
    create(&mut doc, &asked);
    let mut rest = doc.feature_nodes.clone();
    rest.retain(|n| n.id != "feature:sweep_1");
    assert_eq!(rest, before.feature_nodes);
    assert_eq!(doc.feature_nodes.len(), rest.len() + 1);
    assert_eq!(doc.sketches, before.sketches);
    assert_eq!(doc.semantic_refs, before.semantic_refs);
    for (id, expr) in [("bend_radius", "30 mm"), ("pipe_radius", "4 mm")] {
        set(&mut doc, id, expr);
    }
    assert_near(mass(&doc).volume_m3 * 1e9, 16. * PI * along(30.));
}

#[test]
fn bad_requests_and_wrong_shapes_refuse_without_changes() {
    let mut doc = fixture();
    let base = doc.clone();
    let good = request(&doc, "pipe", "path", NewBody);
    let bad = |change: &dyn Fn(&mut SweepCreate)| {
        let mut asked = good.clone();
        change(&mut asked);
        asked
    };
    let cases = [
        bad(&|c| c.document_id = "doc:other".into()),
        bad(&|c| c.revision = "stale".into()),
        bad(&|c| c.name = " ".into()),
        bad(&|c| c.mode = Join),
        bad(&|c| c.profile_ref = "sketch:pipe/profile:absent".into()),
        bad(&|c| c.path_sketch_feature = "feature:bore".into()),
        bad(&|c| c.path_sketch_feature = "feature:pipe".into()),
        // The kernel would silently drop half of this volume.
        bad(&|c| c.path_sketch_feature = "feature:corner".into()),
    ];
    for asked in cases {
        let mut history = DocumentHistory::default();
        let kernel = OcctGeometryKernel::new();
        let result = apply_sweep_create_with_kernel(&mut doc, &asked, &mut history, &kernel);
        assert!(result.is_err(), "{asked:?}");
        assert_eq!(doc, base);
        assert_eq!(history, DocumentHistory::default());
    }
    let error = plan(&base, &request(&base, "pipe", "corner", NewBody)).unwrap_err();
    assert!(error.to_string().contains("sharp corner"), "{error}");
    let mut tight = base.clone();
    set(&mut tight, "bend_radius", "4 mm");
    let error = plan(&tight, &request(&tight, "pipe", "path", NewBody)).unwrap_err();
    assert!(error.to_string().contains("too tight"), "{error}");
}

#[test]
fn only_square_sections_at_a_path_start_are_offered() {
    let kernel = OcctGeometryKernel::new();
    let pairs = |doc: &OcadDocument| -> Vec<(String, String)> {
        let state = sweep_creation_state_with_kernel(doc, &kernel).unwrap();
        state
            .choices
            .into_iter()
            .map(|c| (c.sketch_feature, c.path_sketch_feature))
            .collect()
    };
    let doc = fixture();
    let expected: Vec<_> = ["pipe", "bore", "rail"]
        .iter()
        .flat_map(|s| ["path", "corner"].map(|p| (format!("feature:{s}"), format!("feature:{p}"))))
        .collect();
    assert_eq!(pairs(&doc), expected);
    // A path that starts above the outlines, or leaves them at a slant.
    for (x, y) in [("0 mm", "1 mm"), ("1 mm", "0 mm")] {
        let mut moved = doc.clone();
        let patch: DesignPatch = serde_json::from_value(serde_json::json!({"operations": [
            {"type": "replace_sketch_entity", "sketch_id": "sketch:path", "entity":
                {"type": "point", "id": "ent:p0", "construction": false, "x": x, "y": y}}
        ]}))
        .unwrap();
        apply_patch_to_document(&mut moved, &patch).unwrap();
        assert!(pairs(&moved)
            .iter()
            .all(|(_, path)| path == "feature:corner"));
    }
    // The synthetic kernel must not certify anything.
    let mock = MockGeometryKernel::with_analytic_primitives();
    assert!(plan_sweep_create_with_kernel(&doc, &intent(&doc), &mock).is_err());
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
        plan_document_sweep_create(text, &create).unwrap();
        assert_eq!(bytes(), saved);
        let result = apply_document_sweep_create(text, &create, None).unwrap();
        let applied = opencad_file::read_ocad(text).unwrap();
        assert!(
            apply_document_sweep_create(text, &create, Some(result.history.history.clone()))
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
