//! ADR-123 independent physical, source, refusal and file/history acceptance
//! (integration test: requires OCCT).
use opencad_ai::{DesignPatch, PatchOperation};
use opencad_core::{DocumentId, DocumentMetadata};
use opencad_desktop::{editor::*, loft_creation::*};
use opencad_feature::{FeatureDefinition, FeatureRegistry};
use opencad_file::{apply_patch_to_document, document_design_state, DocumentHistory, OcadDocument};
use opencad_geometry::{GeometryKernel, MassProperties, MockGeometryKernel};
use opencad_kernel_occt::OcctGeometryKernel;
use serde_json::Value;
use std::f64::consts::PI;
use LoftMode::{Cut, Join, NewBody};

const BLOCK: [&str; 3] = ["block_low", "block_mid", "block_top"];
const BORE: [&str; 3] = ["bore_low", "bore_mid", "bore_top"];

fn fixture() -> OcadDocument {
    let mut doc = OcadDocument::new(DocumentMetadata::new(
        DocumentId::new("doc:native_loft_sections").unwrap(),
        "Sections",
    ));
    let patch: DesignPatch = serde_json::from_str(include_str!(
        "../../../examples/agent/create_native_loft_sections_patch.json"
    ))
    .unwrap();
    apply_patch_to_document(&mut doc, &patch).unwrap();
    doc
}

fn intent(doc: &OcadDocument) -> LoftCreate {
    let recipe: Value = serde_json::from_str(include_str!(
        "../../../examples/agent/create_native_loft.json"
    ))
    .unwrap();
    let mut create: LoftCreate = serde_json::from_value(recipe["create"].clone()).unwrap();
    create.revision = feature_tree(doc).unwrap().revision;
    create
}

fn request(doc: &OcadDocument, sections: &[&str], mode: LoftMode) -> LoftCreate {
    LoftCreate {
        sections: sections
            .iter()
            .map(|id| LoftSectionInput {
                sketch_feature: format!("feature:{id}"),
                profile_ref: format!("sketch:{id}/profile:outer"),
            })
            .collect(),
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

fn plan(doc: &OcadDocument, create: &LoftCreate) -> opencad_core::Result<LoftCreatePlan> {
    plan_loft_create_with_kernel(doc, create, &OcctGeometryKernel::new())
}

fn create(doc: &mut OcadDocument, create: &LoftCreate) -> FeatureEditResult {
    let mut history = DocumentHistory::default();
    apply_loft_create_with_kernel(doc, create, &mut history, &OcctGeometryKernel::new()).unwrap()
}

fn close(actual: f64, wanted: f64) {
    assert!(
        (actual - wanted).abs() < wanted.abs() * 5e-7 + 1e-9,
        "{actual} instead of {wanted}"
    );
}

/// Straight-sided solids (mm): the mean-section formula is exact.
fn straight(height: f64, areas: [f64; 3]) -> f64 {
    height / 6. * (areas[0] + 4. * areas[1] + areas[2])
}

#[test]
fn two_sections_match_closed_formulas_in_either_order() {
    let base = fixture();
    for (sections, volume) in [
        (
            ["block_low", "block_mid"],
            straight(15., [1200., 32. * 25., 480.]),
        ),
        (
            ["block_low", "block_top"],
            straight(40., [1200., 35. * 28., 780.]),
        ),
        (["bore_low", "bore_mid"], PI * 15. / 3. * (64. + 40. + 25.)),
        (["bore_mid", "bore_top"], PI * 25. / 3. * (25. + 35. + 49.)),
    ] {
        for order in [sections, [sections[1], sections[0]]] {
            let reviewed = plan(&base, &request(&base, &order, NewBody)).unwrap();
            close(reviewed.volume_m3 * 1e9, volume);
            assert_eq!(reviewed.loft_volume_m3, reviewed.changed_volume_m3);
        }
    }
}

/// Middle circle of equal heights and a common axis: the parameter is one half
/// by symmetry, so the radius is a known parabola.
#[test]
fn smooth_sections_match_an_independent_parabola() {
    let mut doc = fixture();
    set(&mut doc, "top_height", "30 mm");
    let patch: DesignPatch = serde_json::from_value(serde_json::json!({"operations": [
        {"type": "replace_sketch_entity", "sketch_id": "sketch:bore_mid", "entity":
            {"type": "point", "id": "ent:mid_center", "construction": false, "x": "0 mm", "y": "0 mm"}},
        {"type": "replace_sketch_entity", "sketch_id": "sketch:bore_top", "entity":
            {"type": "circle", "id": "ent:top_circle", "construction": false, "center": "ent:top_center", "radius": 0.008}}
    ]}))
    .unwrap();
    apply_patch_to_document(&mut doc, &patch).unwrap();
    // r(t) = 8 - 12 t (1 - t); mean of r^2 = 64 - 192/6 + 144/30.
    let volume = PI * 30. * (64. - 32. + 4.8);
    let reviewed = plan(&doc, &request(&doc, &BORE, NewBody)).unwrap();
    close(reviewed.volume_m3 * 1e9, volume);
    let asked = request(&doc, &BORE, NewBody);
    create(&mut doc, &asked);
    let made = mass(&doc);
    close(made.volume_m3 * 1e9, volume);
    for (a, b) in made.center_of_mass.iter().zip([0., 0., 0.015]) {
        assert!((a - b).abs() < 1e-8, "{:?}", made.center_of_mass);
    }
}

#[test]
fn small_circles_are_admitted() {
    let mut doc = fixture();
    let patch: DesignPatch = serde_json::from_value(serde_json::json!({"operations": [
        {"type": "replace_sketch_entity", "sketch_id": "sketch:bore_low", "entity":
            {"type": "circle", "id": "ent:low_circle", "construction": false, "center": "ent:low_center", "radius": 0.0003}},
        {"type": "replace_sketch_entity", "sketch_id": "sketch:bore_mid", "entity":
            {"type": "circle", "id": "ent:mid_circle", "construction": false, "center": "ent:mid_center", "radius": 0.0002}},
        {"type": "replace_sketch_entity", "sketch_id": "sketch:bore_top", "entity":
            {"type": "circle", "id": "ent:top_circle", "construction": false, "center": "ent:top_center", "radius": 0.00025}}
    ]}))
    .unwrap();
    apply_patch_to_document(&mut doc, &patch).unwrap();
    let volume = PI * 15. / 3. * (0.09 + 0.06 + 0.04);
    let reviewed = plan(&doc, &request(&doc, &BORE[..2], NewBody)).unwrap();
    let error = reviewed.volume_m3 * 1e9 / volume - 1.;
    assert!(error.abs() < 2. * 5e-9 / 2e-4, "{error}");
    plan(&doc, &request(&doc, &BORE, NewBody)).unwrap();
}

#[test]
fn a_loft_can_be_cut_from_and_joined_to_the_body() {
    let base = fixture();
    let mut block = base.clone();
    create(&mut block, &request(&base, &BLOCK[..2], NewBody));
    let state = loft_creation_state_with_kernel(&block, &OcctGeometryKernel::new()).unwrap();
    assert_eq!(state.modes, [Join, Cut]);
    assert_eq!(state.target_feature.as_deref(), Some("feature:loft_1"));
    let bottom = straight(15., [1200., 32. * 25., 480.]);

    // The bore lies inside the block, and both end on the same planes.
    let bore = PI * 15. / 3. * (64. + 40. + 25.);
    let mut drilled = block.clone();
    create(&mut drilled, &request(&block, &BORE[..2], Cut));
    close(mass(&drilled).volume_m3 * 1e9, bottom - bore);

    // The upper half only touches the lower one, so nothing overlaps.
    let upper = straight(25., [480., 27. * 23., 780.]);
    let mut tall = block.clone();
    create(&mut tall, &request(&block, &BLOCK[1..], Join));
    close(mass(&tall).volume_m3 * 1e9, bottom + upper);

    for (sections, mode) in [
        (&BLOCK[..2], NewBody),
        (&BORE[..2], Join),
        (&BORE[1..], Cut),
        (&BLOCK[..2], Cut),
    ] {
        assert!(plan(&block, &request(&block, sections, mode)).is_err());
    }
}

#[test]
fn only_one_live_feature_is_appended() {
    let mut doc = fixture();
    let before = doc.clone();
    let asked = intent(&doc);
    create(&mut doc, &asked);
    assert_eq!(doc.feature_nodes.len(), before.feature_nodes.len() + 1);
    assert_eq!(doc.sketches, before.sketches);
    assert_eq!(doc.semantic_refs, before.semantic_refs);
    let node = doc
        .feature_nodes
        .iter()
        .find(|n| n.id == "feature:loft_1")
        .unwrap();
    let FeatureDefinition::Loft(def) = &node.definition else {
        panic!("{node:?}")
    };
    let order: Vec<_> = def.sections.iter().map(|s| &*s.sketch_feature).collect();
    assert_eq!(
        order,
        [
            "feature:block_low",
            "feature:block_mid",
            "feature:block_top"
        ]
    );
    // Plane heights stay live, and match a loft reviewed at those heights.
    set(&mut doc, "top_height", "50 mm");
    let mut taller = before.clone();
    set(&mut taller, "top_height", "50 mm");
    let reviewed = plan(&taller, &intent(&taller)).unwrap();
    close(mass(&doc).volume_m3, reviewed.volume_m3);
}

#[test]
fn bad_requests_refuse_without_changes() {
    let base = fixture();
    let good = intent(&base);
    let mut cases = vec![
        LoftCreate {
            document_id: "doc:foreign".into(),
            ..good.clone()
        },
        LoftCreate {
            revision: "stale".into(),
            ..good.clone()
        },
        LoftCreate {
            name: " ".into(),
            ..good.clone()
        },
        LoftCreate {
            mode: Join,
            ..good.clone()
        },
        LoftCreate {
            mode: Cut,
            ..good.clone()
        },
    ];
    for sections in [
        &[][..],
        &["block_low"],
        &["block_low", "block_low"],
        &["block_low", "block_top", "block_mid"],
        &["block_mid", "block_low", "block_top"],
        &["block_low", "bore_top"],
        &["block_low", "block_mid", "bore_top"],
        &["block_low", "missing"],
        &[
            "block_low",
            "block_mid",
            "block_top",
            "block_low",
            "block_mid",
            "block_top",
        ],
    ] {
        cases.push(request(&base, sections, NewBody));
    }
    for asked in cases {
        let mut doc = base.clone();
        let mut history = DocumentHistory::default();
        let result = apply_loft_create_with_kernel(
            &mut doc,
            &asked,
            &mut history,
            &OcctGeometryKernel::new(),
        );
        assert!(result.is_err(), "{asked:?}");
        assert_eq!(doc, base);
        assert_eq!(history, DocumentHistory::default());
    }
    // Uneven spacing makes the smooth surface fold back below the first plane.
    let mut uneven = base.clone();
    set(&mut uneven, "mid_height", "0.5 mm");
    set(&mut uneven, "top_height", "200 mm");
    let asked = intent(&uneven);
    let error = plan(&uneven, &asked).unwrap_err().to_string();
    assert!(error.contains("fold or pinch"), "{error}");
}

#[test]
fn only_compatible_outlines_are_offered() {
    let kernel = OcctGeometryKernel::new();
    let state = loft_creation_state_with_kernel(&fixture(), &kernel).unwrap();
    let groups: Vec<_> = state.sections.iter().map(|s| s.group).collect();
    assert_eq!(groups, [0, 0, 0, 1, 1, 1]);
    assert_eq!(state.modes, [NewBody]);
    let mut suppressed = fixture();
    let patch = DesignPatch::new(
        ["block_mid", "block_top"]
            .map(|id| PatchOperation::SetFeatureSuppressed {
                id: format!("feature:{id}"),
                suppressed: true,
            })
            .to_vec(),
    );
    apply_patch_to_document(&mut suppressed, &patch).unwrap();
    let state = loft_creation_state_with_kernel(&suppressed, &kernel).unwrap();
    assert!(state
        .sections
        .iter()
        .all(|s| s.sketch_feature.contains("bore")));
    // Outlines on a single plane have nothing to connect.
    let path = format!(
        "{}/../../examples/native_pattern_stock.ocad.d",
        env!("CARGO_MANIFEST_DIR")
    );
    let stock = opencad_file::read_ocad(&path).unwrap();
    let state = loft_creation_state_with_kernel(&stock, &kernel).unwrap();
    assert!(state.sections.is_empty());
    // The synthetic kernel must not certify anything.
    let base = fixture();
    let mock = MockGeometryKernel::with_analytic_primitives();
    assert!(plan_loft_create_with_kernel(&base, &intent(&base), &mock).is_err());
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
        plan_document_loft_create(text, &create).unwrap();
        assert_eq!(bytes(), saved);
        let result = apply_document_loft_create(text, &create, None).unwrap();
        let applied = opencad_file::read_ocad(text).unwrap();
        assert!(
            apply_document_loft_create(text, &create, Some(result.history.history.clone()))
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
