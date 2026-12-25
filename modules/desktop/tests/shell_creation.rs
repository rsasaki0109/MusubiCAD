//! ADR-120 independent physical, source, refusal and file/history acceptance
//! (integration test: requires OCCT).
use opencad_ai::DesignPatch;
use opencad_core::{DocumentId, DocumentMetadata};
use opencad_desktop::{chamfer_creation, editor::*, fillet_creation, shell_creation::*};
use opencad_feature::{FeatureDefinition, FeatureRegistry};
use opencad_file::{apply_patch_to_document, document_design_state, DocumentHistory, OcadDocument};
use opencad_geometry::{GeometryKernel, MassProperties, MockGeometryKernel};
use opencad_kernel_occt::OcctGeometryKernel;
use serde_json::Value;
use BodySide::{Bottom, MinusX, MinusY, PlusX, PlusY, Top};

fn fixture() -> OcadDocument {
    let mut doc = OcadDocument::new(DocumentMetadata::new(
        DocumentId::new("doc:native_hole_stock").unwrap(),
        "Stock",
    ));
    let patch: DesignPatch = serde_json::from_str(include_str!(
        "../../../examples/agent/create_native_hole_stock_patch.json"
    ))
    .unwrap();
    apply_patch_to_document(&mut doc, &patch).unwrap();
    doc
}

fn intent(doc: &OcadDocument) -> ShellCreate {
    let recipe: Value = serde_json::from_str(include_str!(
        "../../../examples/agent/create_native_shell.json"
    ))
    .unwrap();
    let mut create: ShellCreate = serde_json::from_value(recipe["create"].clone()).unwrap();
    create.revision = feature_tree(doc).unwrap().revision;
    create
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

fn plan(doc: &OcadDocument, create: &ShellCreate) -> opencad_core::Result<ShellCreatePlan> {
    plan_shell_create_with_kernel(doc, create, &OcctGeometryKernel::new())
}

fn create(doc: &mut OcadDocument, create: &ShellCreate) -> FeatureEditResult {
    let mut history = DocumentHistory::default();
    apply_shell_create_with_kernel(doc, create, &mut history, &OcctGeometryKernel::new()).unwrap()
}

/// Volume and centroid in mm from the solid cells between the wall planes.
fn walls(size: [f64; 3], open: &[BodySide], t: f64) -> (f64, [f64; 3]) {
    let ends = [(MinusX, PlusX), (MinusY, PlusY), (Bottom, Top)];
    let cells: Vec<[(f64, f64, bool); 3]> = (0..3)
        .map(|i| {
            let low = if open.contains(&ends[i].0) { 0. } else { t };
            let high = size[i] - if open.contains(&ends[i].1) { 0. } else { t };
            [(0., low, true), (low, high, false), (high, size[i], true)]
        })
        .collect();
    let (mut volume, mut moment) = (0., [0.; 3]);
    for x in cells[0] {
        for y in cells[1] {
            for z in cells[2] {
                if x.2 || y.2 || z.2 {
                    let part: f64 = [x, y, z].iter().map(|c| c.1 - c.0).product();
                    volume += part;
                    for (m, c) in moment.iter_mut().zip([x, y, z]) {
                        *m += part * (c.0 + c.1) / 2.;
                    }
                }
            }
        }
    }
    (volume, moment.map(|m| m / volume))
}

fn check(doc: &OcadDocument, (volume, center): (f64, [f64; 3])) {
    let mass = mass(doc);
    assert!(
        (mass.volume_m3 * 1e9 - volume).abs() < 1e-3,
        "{} mm3 instead of {volume} mm3",
        mass.volume_m3 * 1e9
    );
    for (actual, wanted) in mass.center_of_mass.into_iter().zip(center) {
        assert!((actual * 1e3 - wanted).abs() < 1e-6, "{actual} {wanted}");
    }
}

fn round_corners(doc: &mut OcadDocument, corners: &[BodyCorner]) {
    for corner in corners {
        let request = fillet_creation::FilletCreate {
            document_id: "doc:native_hole_stock".into(),
            revision: feature_tree(doc).unwrap().revision,
            selection: fillet_creation::FilletSelection::VerticalEdge { corner: *corner },
            radius: "5 mm".into(),
            name: "Corner".into(),
        };
        fillet_creation::apply_fillet_create_with_kernel(
            doc,
            &request,
            &mut DocumentHistory::default(),
            &OcctGeometryKernel::new(),
        )
        .unwrap();
    }
}

#[test]
fn every_kind_of_opening_matches_independent_walls() {
    let doc = fixture();
    let cases: [(&[BodySide], &str, f64); 8] = [
        (&[Top], "2 mm", 2.),
        (&[Top], "0.6 cm", 6.),
        (&[Bottom], "1 mm", 1.),
        (&[Top, Bottom], "seat_depth / 2", 2.),
        (&[MinusX], "2 mm", 2.),
        (&[PlusY, MinusY], "1.5 mm", 1.5),
        (&[MinusY, Top], "2 mm", 2.),
        (&[Top, PlusX, PlusY], "3 mm", 3.),
    ];
    for (open, thickness, t) in cases {
        let request = ShellCreate {
            open_faces: open.to_vec(),
            thickness: thickness.into(),
            ..intent(&doc)
        };
        let reviewed = plan(&doc, &request).unwrap();
        let mut made = doc.clone();
        create(&mut made, &request);
        let expected = walls([40., 30., 10.], open, t);
        check(&made, expected);
        assert!((reviewed.volume_m3 * 1e9 - expected.0).abs() < 1e-6);
        assert!((reviewed.removed_volume_m3 * 1e9 - 12000. + expected.0).abs() < 1e-6);
        assert!(!reviewed.evidence.no_op);
    }
}

#[test]
fn a_shell_appends_one_feature_and_follows_its_parameters() {
    let mut doc = fixture();
    let before = doc.clone();
    // The order of the request does not change the document.
    let request = ShellCreate {
        open_faces: vec![PlusX, Top],
        thickness: "seat_depth / 2".into(),
        ..intent(&doc)
    };
    let sorted = ShellCreate {
        open_faces: vec![Top, PlusX],
        ..request.clone()
    };
    assert_eq!(
        plan(&doc, &request).unwrap().patch,
        plan(&doc, &sorted).unwrap().patch
    );
    create(&mut doc, &request);
    assert_eq!(doc.sketches, before.sketches);
    assert_eq!(doc.feature_nodes.len(), before.feature_nodes.len() + 1);
    assert_eq!(
        doc.semantic_refs[..before.semantic_refs.len()],
        before.semantic_refs[..]
    );
    let node = doc.feature_nodes.iter().find(|n| n.id == "feature:shell_1");
    let FeatureDefinition::Shell(shell) = &node.unwrap().definition else {
        panic!("not a shell");
    };
    assert_eq!(shell.target_feature, "feature:extrude_base");
    assert_eq!(shell.thickness_expr.as_deref(), Some("seat_depth / 2"));
    for (id, role) in shell.open_face_refs.iter().zip(["top", "+x"]) {
        let reference = doc.semantic_refs.iter().find(|r| r.ref_id.as_str() == id);
        assert_eq!(
            reference.unwrap().semantic.role.as_deref(),
            Some(role),
            "{id}"
        );
    }
    check(&doc, walls([40., 30., 10.], &[Top, PlusX], 2.));
    doc.parameters
        .set_expr("param:stock_height", "14 mm")
        .unwrap();
    doc.parameters.set_expr("param:seat_depth", "3 mm").unwrap();
    check(&doc, walls([40., 30., 14.], &[Top, PlusX], 1.5));
}

#[test]
fn a_box_with_rounded_corners_opens_at_the_top_and_bottom() {
    let quarter = 1. - std::f64::consts::FRAC_PI_4;
    for (corners, open, height) in [
        (&[BodyCorner::MinusXPlusY][..], vec![Bottom], 8.),
        (
            &[
                BodyCorner::PlusXPlusY,
                BodyCorner::MinusXPlusY,
                BodyCorner::PlusXMinusY,
                BodyCorner::MinusXMinusY,
            ][..],
            vec![Top, Bottom],
            10.,
        ),
    ] {
        let mut doc = fixture();
        round_corners(&mut doc, corners);
        let state = shell_creation_state_with_kernel(&doc, &OcctGeometryKernel::new()).unwrap();
        let faces: Vec<_> = state.faces.iter().map(|f| f.face).collect();
        assert_eq!(faces, [Top, Bottom]);
        let radii = state.body.unwrap().corner_radii_m;
        assert_eq!(
            radii.iter().filter(|r| (*r - 0.005).abs() < 1e-9).count(),
            corners.len()
        );
        let side = ShellCreate {
            open_faces: vec![PlusX],
            ..intent(&doc)
        };
        assert!(plan(&doc, &side).is_err());
        let request = ShellCreate {
            open_faces: open,
            ..intent(&doc)
        };
        create(&mut doc, &request);
        // Radius 5 mm outside leaves 3 mm inside a 2 mm wall.
        let n = corners.len() as f64;
        let outer = 40. * 30. - n * 25. * quarter;
        let inner = 36. * 26. - n * 9. * quarter;
        let volume = mass(&doc).volume_m3 * 1e9;
        assert!((volume - outer * 10. + inner * height).abs() < 1e-3);
    }
}

#[test]
fn invalid_requests_refuse_without_touching_source_or_history() {
    let doc = fixture();
    let good = intent(&doc);
    let with = |open: &[BodySide], thickness: &str| ShellCreate {
        open_faces: open.to_vec(),
        thickness: thickness.into(),
        ..good.clone()
    };
    let cases = [
        (
            ShellCreate {
                document_id: "doc:foreign".into(),
                ..good.clone()
            },
            "stale or foreign",
        ),
        (
            ShellCreate {
                revision: "stale".into(),
                ..good.clone()
            },
            "stale or foreign",
        ),
        (
            ShellCreate {
                name: " ".into(),
                ..good.clone()
            },
            "name is required",
        ),
        (with(&[], "2 mm"), "at least one open face"),
        (with(&[Top, Top], "2 mm"), "only once"),
        (with(&[Top], "2"), "thickness"),
        (with(&[Top], "2 deg"), "thickness"),
        (with(&[Top], "seat_angle"), "thickness"),
        (with(&[Top], "0 mm"), "thickness"),
        (with(&[Top], "-2 mm"), "thickness"),
        (with(&[PlusX], "5 mm"), "too thick"),
        (
            with(&[Top, Bottom, PlusX, MinusX, PlusY], "2 mm"),
            "outer size",
        ),
        // OCCT returns a wrong solid for a 1 mm deep hollow and an open mesh
        // for thin walls; neither may be published.
        (with(&[Top], "9 mm"), "uniform walls"),
        (with(&[Top], "0.3 mm"), "display mesh"),
    ];
    for (request, message) in cases {
        let (mut candidate, mut history) = (doc.clone(), DocumentHistory::default());
        let kernel = OcctGeometryKernel::new();
        let error = apply_shell_create_with_kernel(&mut candidate, &request, &mut history, &kernel)
            .expect_err(message)
            .to_string();
        assert!(error.contains(message), "{message}: {error}");
        assert_eq!(candidate, doc);
        assert_eq!(history, DocumentHistory::default());
    }
}

#[test]
fn other_bodies_offer_nothing() {
    let kernel = OcctGeometryKernel::new();
    let offers = |doc: &OcadDocument| {
        let state = shell_creation_state_with_kernel(doc, &kernel).unwrap();
        assert_eq!(state.body.is_some(), !state.faces.is_empty());
        state.body.is_some()
    };
    let mut chamfered = fixture();
    assert!(offers(&chamfered));
    // Its setbacks look like a rounded corner; only the volume differs.
    let request = chamfer_creation::ChamferCreate {
        document_id: "doc:native_hole_stock".into(),
        revision: feature_tree(&chamfered).unwrap().revision,
        selection: chamfer_creation::ChamferSelection::VerticalEdge {
            corner: BodyCorner::PlusXPlusY,
        },
        distance: "5 mm".into(),
        name: "Corner".into(),
    };
    chamfer_creation::apply_chamfer_create_with_kernel(
        &mut chamfered,
        &request,
        &mut DocumentHistory::default(),
        &kernel,
    )
    .unwrap();
    assert!(!offers(&chamfered));
    let mut hollow = fixture();
    let request = intent(&hollow);
    create(&mut hollow, &request);
    assert!(!offers(&hollow));
    for name in [
        "bracket_boss_join",
        "native_revolve_profile",
        "revolve_bushing",
        "bracket_hole_ring",
    ] {
        let path = format!(
            "{}/../../examples/{name}.ocad.d",
            env!("CARGO_MANIFEST_DIR")
        );
        assert!(!offers(&opencad_file::read_ocad(&path).unwrap()), "{name}");
    }
    let mock = MockGeometryKernel::with_analytic_primitives();
    let state = shell_creation_state_with_kernel(&fixture(), &mock);
    assert!(!state.is_ok_and(|state| state.body.is_some()));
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
        plan_document_shell_create(text, &create).unwrap();
        assert_eq!(bytes(), saved);
        let result = apply_document_shell_create(text, &create, None).unwrap();
        let applied = opencad_file::read_ocad(text).unwrap();
        assert!(
            apply_document_shell_create(text, &create, Some(result.history.history.clone()))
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
