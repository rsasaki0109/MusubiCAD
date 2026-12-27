//! ADR-118 independent physical, source, refusal and file/history acceptance
//! (integration test: requires OCCT).
use opencad_ai::{DesignPatch, PatchOperation};
use opencad_core::{DocumentId, DocumentMetadata};
use opencad_desktop::{chamfer_creation::*, editor::*, hole_creation};
use opencad_feature::{FeatureDefinition, FeatureRegistry};
use opencad_file::{apply_patch_to_document, document_design_state, DocumentHistory, OcadDocument};
use opencad_geometry::{GeometryKernel, MassProperties, MockGeometryKernel};
use opencad_kernel_occt::OcctGeometryKernel;
use serde_json::{json, Value};

/// Uncut plate with a corner at the origin, in millimetres.
const PLATE: [f64; 3] = [40., 30., 10.];
const SIDES: [BodySide; 4] = [
    BodySide::PlusX,
    BodySide::MinusX,
    BodySide::PlusY,
    BodySide::MinusY,
];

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

fn intent(doc: &OcadDocument) -> ChamferCreate {
    let recipe: Value = serde_json::from_str(include_str!(
        "../../../examples/agent/create_native_chamfer.json"
    ))
    .unwrap();
    let mut create: ChamferCreate = serde_json::from_value(recipe["create"].clone()).unwrap();
    create.revision = feature_tree(doc).unwrap().revision;
    create
}

fn edge(side: BodySide) -> ChamferSelection {
    ChamferSelection::TopEdge { side }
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

fn offered(doc: &OcadDocument) -> Vec<ChamferSelection> {
    chamfer_creation_state_with_kernel(doc, &OcctGeometryKernel::new())
        .unwrap()
        .choices
        .into_iter()
        .map(|c| c.selection)
        .collect()
}

const CORNERS: [BodyCorner; 4] = [
    BodyCorner::PlusXPlusY,
    BodyCorner::MinusXPlusY,
    BodyCorner::PlusXMinusY,
    BodyCorner::MinusXMinusY,
];

fn corner_sides(corner: BodyCorner) -> [BodySide; 2] {
    match corner {
        BodyCorner::PlusXPlusY => [BodySide::PlusX, BodySide::PlusY],
        BodyCorner::MinusXPlusY => [BodySide::MinusX, BodySide::PlusY],
        BodyCorner::PlusXMinusY => [BodySide::PlusX, BodySide::MinusY],
        BodyCorner::MinusXMinusY => [BodySide::MinusX, BodySide::MinusY],
    }
}

fn axis_of(side: BodySide) -> (usize, bool) {
    match side {
        BodySide::PlusX => (0, true),
        BodySide::MinusX => (0, false),
        BodySide::PlusY => (1, true),
        BodySide::MinusY => (1, false),
        BodySide::Top => (2, true),
        BodySide::Bottom => (2, false),
    }
}

/// Volume (mm^3) and centre (mm) of the bevelled plate, by integrating the
/// remaining cross-section through the depth `t` of the cut. This does not use
/// the closed forms of the implementation.
fn bevelled_plate(selection: ChamferSelection, r: f64) -> (f64, [f64; 3]) {
    let (face, one_side) = match selection {
        ChamferSelection::TopEdge { side } => (BodySide::Top, Some(side)),
        // The same cut, seen from the x side of the corner.
        ChamferSelection::VerticalEdge { corner } => {
            let [x, y] = corner_sides(corner);
            (x, Some(y))
        }
        ChamferSelection::FacePerimeter { face } => (face, None),
    };
    let (axis, positive) = axis_of(face);
    let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
    let mut volume = PLATE[0] * PLATE[1] * PLATE[2];
    let mut moment = PLATE.map(|size| volume * size / 2.);
    let steps = 20_000;
    for k in 0..steps {
        let depth = r * (k as f64 + 0.5) / steps as f64;
        let inset = r - depth;
        let dt = r / steps as f64;
        let level = if positive { PLATE[axis] - depth } else { depth };
        // [low, high] of the remaining section along u and v.
        let mut section = [[0., PLATE[u]], [0., PLATE[v]]];
        for (n, along) in [(0, u), (1, v)] {
            for high in [false, true] {
                if one_side.map_or(true, |side| axis_of(side) == (along, high)) {
                    section[n][usize::from(high)] += if high { -inset } else { inset };
                }
            }
        }
        let area = |s: [[f64; 2]; 2]| (s[0][1] - s[0][0]) * (s[1][1] - s[1][0]);
        let (full, left) = (PLATE[u] * PLATE[v], area(section));
        volume -= (full - left) * dt;
        moment[axis] -= (full - left) * dt * level;
        moment[u] -= (full * PLATE[u] / 2. - left * (section[0][0] + section[0][1]) / 2.) * dt;
        moment[v] -= (full * PLATE[v] / 2. - left * (section[1][0] + section[1][1]) / 2.) * dt;
    }
    (volume, moment.map(|m| m / volume))
}

fn assert_plate(doc: &OcadDocument, selection: ChamferSelection, r: f64) {
    let actual = mass(doc);
    let (volume, center) = bevelled_plate(selection, r);
    let slack = 1e-4;
    assert!(
        (actual.volume_m3 * 1e9 - volume).abs() < slack,
        "{selection:?} r={r}: {} != {volume}",
        actual.volume_m3 * 1e9
    );
    for (a, b) in actual.center_of_mass.into_iter().zip(center) {
        assert!(
            (a * 1e3 - b).abs() < 1e-5,
            "{selection:?} r={r}: {:?} != {center:?}",
            actual.center_of_mass
        );
    }
}

#[test]
fn every_offered_selection_matches_an_independent_integral() {
    let base = fixture();
    let kernel = OcctGeometryKernel::new();
    let state = chamfer_creation_state_with_kernel(&base, &kernel).unwrap();
    let mut expected: Vec<_> = SIDES.map(edge).to_vec();
    expected.extend(CORNERS.map(|corner| ChamferSelection::VerticalEdge { corner }));
    expected.extend(
        [
            BodySide::Top,
            BodySide::Bottom,
            BodySide::PlusX,
            BodySide::MinusX,
            BodySide::PlusY,
            BodySide::MinusY,
        ]
        .map(|face| ChamferSelection::FacePerimeter { face }),
    );
    assert_eq!(
        state
            .choices
            .iter()
            .map(|c| c.selection)
            .collect::<Vec<_>>(),
        expected
    );
    for choice in &state.choices {
        for r in [0.5, 4.5] {
            assert!(r < choice.distance_limit_m * 1e3);
            let create = ChamferCreate {
                selection: choice.selection,
                distance: format!("{r} mm"),
                ..intent(&base)
            };
            let mut doc = base.clone();
            let plan = plan_chamfer_create_with_kernel(&doc, &create, &kernel).unwrap();
            apply_chamfer_create_with_kernel(
                &mut doc,
                &create,
                &mut DocumentHistory::default(),
                &kernel,
            )
            .unwrap();
            assert_plate(&doc, choice.selection, r);
            let volume = bevelled_plate(choice.selection, r).0;
            assert!((plan.volume_m3 * 1e9 - volume).abs() < 1e-3);
            assert!((plan.removed_volume_m3 * 1e9 - (12_000. - volume)).abs() < 1e-3);
        }
    }
}

#[test]
fn a_chamfer_appends_one_feature_and_reuses_a_matching_reference() {
    let base = fixture();
    let kernel = OcctGeometryKernel::new();
    let create = intent(&base);
    let plan = plan_chamfer_create_with_kernel(&base, &create, &kernel).unwrap();
    assert!(plan.adds_reference);
    assert_eq!(plan.reference_id, "ref:edge:extrude_base_top_plus_x");
    assert_eq!(plan.patch.operations.len(), 2);

    let mut doc = base.clone();
    let mut history = DocumentHistory::default();
    apply_chamfer_create_with_kernel(&mut doc, &create, &mut history, &kernel).unwrap();
    assert_eq!(doc.parameters, base.parameters);
    assert_eq!(doc.sketches, base.sketches);
    assert_eq!(
        doc.semantic_refs[..base.semantic_refs.len()],
        base.semantic_refs[..]
    );
    let node = doc
        .feature_nodes
        .iter()
        .find(|n| n.id == "feature:chamfer_1");
    let FeatureDefinition::Chamfer(def) = &node.unwrap().definition else {
        panic!("expected a chamfer")
    };
    assert_eq!(def.target_feature, "feature:extrude_base");
    assert_eq!(def.distance_expr.as_deref(), Some("2 mm"));
    assert_eq!(
        def.edge_ref.as_deref(),
        Some("ref:edge:extrude_base_top_plus_x")
    );

    // The plate already owns a plain reference to its top face.
    let whole_top = ChamferCreate {
        selection: ChamferSelection::FacePerimeter {
            face: BodySide::Top,
        },
        ..intent(&base)
    };
    let plan = plan_chamfer_create_with_kernel(&base, &whole_top, &kernel).unwrap();
    assert!(!plan.adds_reference);
    assert_eq!(plan.reference_id, "ref:face:plate_entry");
    assert!(matches!(
        plan.patch.operations[..],
        [PatchOperation::AddFeature { .. }]
    ));
}

#[test]
fn a_distance_parameter_stays_live() {
    let mut doc = fixture();
    let kernel = OcctGeometryKernel::new();
    let create = ChamferCreate {
        distance: "seat_depth / 2".into(),
        ..intent(&doc)
    };
    apply_chamfer_create_with_kernel(&mut doc, &create, &mut DocumentHistory::default(), &kernel)
        .unwrap();
    assert_plate(&doc, create.selection, 2.);
    doc.parameters.set_expr("param:seat_depth", "6 mm").unwrap();
    assert_plate(&doc, create.selection, 3.);
}

#[test]
fn further_chamfers_build_on_the_current_body() {
    let mut doc = fixture();
    let kernel = OcctGeometryKernel::new();
    let mut history = DocumentHistory::default();
    apply_chamfer_create_with_kernel(&mut doc.clone(), &intent(&doc), &mut history, &kernel)
        .unwrap();
    let create = intent(&doc);
    apply_chamfer_create_with_kernel(&mut doc, &create, &mut history, &kernel).unwrap();
    // The bevelled edge and the edges that now end on it are gone.
    assert_eq!(offered(&doc)[0], edge(BodySide::MinusX));
    assert!(!offered(&doc).contains(&edge(BodySide::PlusX)));
    let second = ChamferCreate {
        selection: edge(BodySide::MinusX),
        ..intent(&doc)
    };
    let plan = plan_chamfer_create_with_kernel(&doc, &second, &kernel).unwrap();
    assert_eq!(plan.feature_id, "feature:chamfer_2");
    assert_eq!(plan.choice.target_feature, "feature:chamfer_1");
    apply_chamfer_create_with_kernel(&mut doc, &second, &mut history, &kernel).unwrap();
    // Two separate bevels, 30 mm long.
    let expected = 12_000. - 2. * 0.5 * 4. * 30.;
    assert!((mass(&doc).volume_m3 * 1e9 - expected).abs() < 1e-3);
    assert!((mass(&doc).center_of_mass[0] * 1e3 - 20.).abs() < 1e-6);
}

#[test]
fn all_four_vertical_corners_can_be_cut_and_follow_the_height() {
    let mut doc = fixture();
    let kernel = OcctGeometryKernel::new();
    let mut history = DocumentHistory::default();
    for corner in CORNERS {
        let create = ChamferCreate {
            selection: ChamferSelection::VerticalEdge { corner },
            distance: "5 mm".into(),
            ..intent(&doc)
        };
        apply_chamfer_create_with_kernel(&mut doc, &create, &mut history, &kernel).unwrap();
    }
    let role = |id: &str| {
        let reference = doc.semantic_refs.iter().find(|r| r.ref_id.as_str() == id);
        reference.unwrap().semantic.role.clone().unwrap()
    };
    assert_eq!(role("ref:edge:extrude_base_plus_x_plus_y"), "+x@+y");
    assert_eq!(role("ref:edge:chamfer_1_minus_x_plus_y"), "-x@+y");
    let expected = |height: f64| (40. * 30. - 4. * 0.5 * 25.) * height;
    let check = |doc: &OcadDocument, height: f64| {
        let mass = mass(doc);
        assert!((mass.volume_m3 * 1e9 - expected(height)).abs() < 1e-3);
        for (actual, wanted) in mass.center_of_mass.into_iter().zip([20., 15., height / 2.]) {
            assert!((actual * 1e3 - wanted).abs() < 1e-6);
        }
    };
    check(&doc, 10.);
    doc.parameters
        .set_expr("param:stock_height", "14 mm")
        .unwrap();
    check(&doc, 14.);
}

#[test]
fn a_distance_that_reaches_a_hole_is_refused() {
    let mut doc = fixture();
    let kernel = OcctGeometryKernel::new();
    let recipe: Value = serde_json::from_str(include_str!(
        "../../../examples/agent/create_native_hole.json"
    ))
    .unwrap();
    let mut hole: hole_creation::HoleCreate =
        serde_json::from_value(recipe["create"].clone()).unwrap();
    hole.revision = feature_tree(&doc).unwrap().revision;
    hole_creation::apply_hole_create_with_kernel(
        &mut doc,
        &hole,
        &mut DocumentHistory::default(),
        &kernel,
    )
    .unwrap();
    // The hole opens on both faces, so their outlines are not plain rectangles.
    let offered = offered(&doc);
    assert!(SIDES.iter().all(|side| offered.contains(&edge(*side))));
    for face in [BodySide::Top, BodySide::Bottom] {
        assert!(!offered.contains(&ChamferSelection::FacePerimeter { face }));
    }
    // The counterbore (centre y = 9 mm, distance 5.5 mm) starts 3.5 mm inside.
    let before = mass(&doc).volume_m3;
    for (distance, fits) in [("3.4 mm", true), ("3.6 mm", false)] {
        let create = ChamferCreate {
            selection: edge(BodySide::MinusY),
            distance: distance.into(),
            ..intent(&doc)
        };
        let mut candidate = doc.clone();
        let result = apply_chamfer_create_with_kernel(
            &mut candidate,
            &create,
            &mut DocumentHistory::default(),
            &kernel,
        );
        assert_eq!(result.is_ok(), fits, "{distance}: {result:?}");
        if fits {
            let removed = (before - mass(&candidate).volume_m3) * 1e9;
            let expected = 0.5 * 3.4 * 3.4 * 40.;
            assert!((removed - expected).abs() < 1e-3);
        } else {
            assert_eq!(candidate, doc);
        }
    }
}

#[test]
fn invalid_requests_refuse_without_touching_source_or_history() {
    let base = fixture();
    let kernel = OcctGeometryKernel::new();
    let refused = |source: &OcadDocument, create: &ChamferCreate, label: &str| {
        let mut doc = source.clone();
        let mut history = DocumentHistory::default();
        assert!(
            apply_chamfer_create_with_kernel(&mut doc, create, &mut history, &kernel).is_err(),
            "{label}"
        );
        assert_eq!(&doc, source, "{label}");
        assert_eq!(history, DocumentHistory::default(), "{label}");
    };
    let good = intent(&base);
    for distance in [
        "2",
        "2 deg",
        "seat_angle",
        "missing",
        "0 mm",
        "-1 mm",
        "10 mm",
        "11 mm",
        "",
    ] {
        let create = ChamferCreate {
            distance: distance.into(),
            ..good.clone()
        };
        refused(&base, &create, distance);
    }
    let bad = |change: fn(&mut ChamferCreate)| {
        let mut create = good.clone();
        change(&mut create);
        create
    };
    refused(
        &base,
        &bad(|c| c.document_id = "doc:other".into()),
        "document",
    );
    refused(&base, &bad(|c| c.revision = "stale".into()), "revision");
    refused(&base, &bad(|c| c.name = " ".into()), "name");
    refused(&base, &bad(|c| c.selection = edge(BodySide::Top)), "side");
    let mut strict = base.clone();
    strict.assertions.push(opencad_core::Assertion::new(
        "assertion:impossible",
        "Too small envelope",
        opencad_core::AssertionSeverity::Required,
        opencad_core::AssertionKind::BoundingBoxWithin {
            max_m: [0.001, 0.001, 0.001],
        },
    ));
    refused(&strict, &intent(&strict), "assertion");
    let mut wire = serde_json::to_value(&good).unwrap();
    wire["selection"]["kernel_edge_id"] = json!(4);
    assert!(serde_json::from_value::<ChamferCreate>(wire).is_err());
}

#[test]
fn unsupported_bodies_offer_nothing() {
    // The analytic Mock cannot cut an edge, so it must not claim one.
    let state = chamfer_creation_state_with_kernel(
        &fixture(),
        &MockGeometryKernel::with_analytic_primitives(),
    );
    assert!(!state.is_ok_and(|state| !state.choices.is_empty()));
    for name in ["native_revolve_profile", "revolve_bushing"] {
        let path = format!(
            "{}/../../examples/{name}.ocad.d",
            env!("CARGO_MANIFEST_DIR")
        );
        let state = inspect_document_chamfer_creation(&path).unwrap();
        assert!(state.choices.is_empty(), "{name}: {:?}", state.choices);
    }
    // The plate's top edges lie below the boss, but its corners are plain.
    let path = format!(
        "{}/../../examples/bracket_boss_join.ocad.d",
        env!("CARGO_MANIFEST_DIR")
    );
    let doc = opencad_file::read_ocad(&path).unwrap();
    assert_eq!(
        offered(&doc),
        CORNERS.map(|corner| ChamferSelection::VerticalEdge { corner })
    );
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
        plan_document_chamfer_create(text, &create).unwrap();
        assert_eq!(bytes(), saved);
        let result = apply_document_chamfer_create(text, &create, None).unwrap();
        let applied = opencad_file::read_ocad(text).unwrap();
        assert!(
            apply_document_chamfer_create(text, &create, Some(result.history.history.clone()))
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

/// Edge splits of the built part, and the ends of each in millimetres.
fn splits(doc: &OcadDocument) -> Vec<[[f64; 3]; 2]> {
    let kernel = OcctGeometryKernel::new();
    let mut model = doc.clone().into_part_model();
    let registry = FeatureRegistry::with_defaults();
    model
        .regenerate(
            &kernel,
            &registry,
            Some(&doc.parameters),
            Some(&doc.semantic_refs),
        )
        .unwrap();
    let body = model.active_body().unwrap();
    let ids = kernel.flat_face_splits(body).unwrap();
    ids.into_iter()
        .map(|id| {
            let ends = kernel.edge_endpoints(body, id).unwrap();
            ends.map(|p| p.map(|v| v * 1000.))
        })
        .collect()
}

fn example(path: &str) -> OcadDocument {
    let root = env!("CARGO_MANIFEST_DIR");
    opencad_file::read_ocad(format!("{root}/../../examples/{path}")).unwrap()
}

/// ADR-151: the kernel never finishes a trial chamfer next to a split flat face.
#[test]
fn edges_beside_a_split_flat_face_are_never_tried() {
    assert!(splits(&fixture()).is_empty());

    // A box from triangles: one diagonal across each of its six faces.
    let mesh = example("parent_context_hinge.ocad.d/parts/mechanism.ocad.d/parts/box.ocad.d");
    let found = splits(&mesh);
    assert_eq!(found.len(), 6);
    for [a, b] in &found {
        let changed = (0..3).filter(|&i| (a[i] - b[i]).abs() > 1e-6).count();
        assert_eq!(changed, 2, "{a:?} {b:?}");
    }
    assert!(offered(&mesh).is_empty());

    // Round hubs joined to a bar: their arcs split the top and the bottom.
    let arm = example("coupled_arm.ocad.d/parts/forearm.ocad.d");
    let found = splits(&arm);
    assert!(!found.is_empty());
    for [a, b] in &found {
        assert!((a[2] - b[2]).abs() < 1e-6, "{a:?} {b:?}");
        assert!(a[2].abs() < 1e-6 || (a[2] - 12.).abs() < 1e-6, "{a:?}");
    }
    assert!(offered(&arm).is_empty());

    // A request that names such an edge is refused, not tried.
    let mut create = intent(&arm);
    create.document_id = arm.metadata.id.as_str().into();
    create.selection = edge(BodySide::PlusX);
    let error = plan_chamfer_create_with_kernel(&arm, &create, &OcctGeometryKernel::new());
    assert!(error.is_err());
}
