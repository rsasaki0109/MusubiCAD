//! ADR-116 independent physical, source, refusal and file/history acceptance.
use opencad_ai::{DesignPatch, PatchOperation};
use opencad_core::{DocumentId, DocumentMetadata};
use opencad_desktop::{editor::*, revolve_creation::*};
use opencad_feature::{FeatureDefinition, FeatureRegistry};
use opencad_file::{apply_patch_to_document, document_design_state, DocumentHistory, OcadDocument};
use opencad_geometry::{GeometryKernel, MockGeometryKernel};
use opencad_kernel_occt::OcctGeometryKernel;
use opencad_sketch::workplane::{GlobalPlane, Workplane};
use serde_json::{json, Value};
use std::f64::consts::PI;

#[path = "../../geometry/tests/support/mesh_evidence.rs"]
mod mesh_evidence;

const SKETCH: &str = "feature:sketch_revolve_profile";

/// Rectangle u = 15..25 mm, v = -7..13 mm, and a datum axis at u = 5 mm along +V.
fn fixture() -> OcadDocument {
    let mut doc = OcadDocument::new(DocumentMetadata::new(
        DocumentId::new("doc:native_revolve_profile").unwrap(),
        "Native revolve profile",
    ));
    let patch: DesignPatch = serde_json::from_str(include_str!(
        "../../../examples/agent/create_native_revolve_profile_patch.json"
    ))
    .unwrap();
    apply_patch_to_document(&mut doc, &patch).unwrap();
    doc
}

fn intent(doc: &OcadDocument) -> RevolveCreate {
    let recipe: Value = serde_json::from_str(include_str!(
        "../../../examples/agent/create_native_revolve.json"
    ))
    .unwrap();
    let mut create: RevolveCreate = serde_json::from_value(recipe["create"].clone()).unwrap();
    create.revision = feature_tree(doc).unwrap().revision;
    create
}

fn global(axis: GlobalAxis, reversed: bool) -> RevolveAxis {
    RevolveAxis::Global { axis, reversed }
}

fn near(a: [f64; 3], b: [f64; 3], eps: f64) {
    for (x, y) in a.into_iter().zip(b) {
        assert!((x - y).abs() < eps, "{a:?} != {b:?}");
    }
}

/// Annular sector in millimetres: radii `a..b`, height `h`, sweep `t`, starting
/// at `origin` with radial direction `x` and right-handed axis `z`.
struct Sector {
    a: f64,
    b: f64,
    h: f64,
    t: f64,
    origin: [f64; 3],
    x: [f64; 3],
    z: [f64; 3],
}

impl Sector {
    fn y(&self) -> [f64; 3] {
        let (z, x) = (self.z, self.x);
        [
            z[1] * x[2] - z[2] * x[1],
            z[2] * x[0] - z[0] * x[2],
            z[0] * x[1] - z[1] * x[0],
        ]
    }
    fn at(&self, r: f64, t: f64, h: f64) -> [f64; 3] {
        let y = self.y();
        std::array::from_fn(|i| {
            (self.origin[i] + self.z[i] * h + r * (self.x[i] * t.cos() + y[i] * t.sin())) / 1000.
        })
    }
    fn volume(&self) -> f64 {
        (self.b * self.b - self.a * self.a) * self.t * self.h / 2.
    }
    fn center(&self) -> [f64; 3] {
        let d = 2. * (self.b.powi(3) - self.a.powi(3))
            / (3. * (self.b.powi(2) - self.a.powi(2)) * self.t);
        let y = self.y();
        std::array::from_fn(|i| {
            (self.origin[i]
                + self.z[i] * self.h / 2.
                + d * (self.x[i] * self.t.sin() + y[i] * (1. - self.t.cos())))
                / 1000.
        })
    }
}

fn measure<K: GeometryKernel>(doc: &OcadDocument, kernel: &K, sector: &Sector) {
    let mut model = doc.clone().into_part_model();
    model
        .regenerate(
            kernel,
            &FeatureRegistry::with_defaults(),
            Some(&doc.parameters),
            Some(&doc.semantic_refs),
        )
        .unwrap();
    let body = model.active_body().unwrap();
    let mass = kernel.mass_properties(body, 1.).unwrap();
    assert!(
        (mass.volume_m3 * 1e9 - sector.volume()).abs() < 1e-4,
        "{mass:?} != {}",
        sector.volume()
    );
    near(mass.center_of_mass, sector.center(), 1e-9);
    let mesh = kernel
        .tessellate(
            body,
            &opencad_geometry::TessellationSettings {
                linear_deflection: 1e-5,
                angular_deflection_deg: 4.,
            },
        )
        .unwrap();
    let (volume, center) = mesh_evidence::integrated(&mesh, false);
    assert!((volume * 1e9 - sector.volume()).abs() < sector.volume() * 2e-3);
    near(center, sector.center(), 1e-5);
    // Real start and end corners reject an equal volume swept the wrong way.
    for r in [sector.a, sector.b] {
        for t in [0., sector.t] {
            for h in [0., sector.h] {
                let wanted = sector.at(r, t, h);
                assert!(
                    mesh.positions
                        .iter()
                        .any(|p| p
                            .iter()
                            .zip(wanted)
                            .all(|(a, b)| (f64::from(*a) - b).abs() < 3e-7)),
                    "missing corner {wanted:?}"
                );
            }
        }
    }
}

type Create<'a> = &'a dyn Fn(&OcadDocument, &RevolveCreate) -> OcadDocument;

fn both(test: fn(Create)) {
    fn create<K: GeometryKernel>(
        doc: &OcadDocument,
        create: &RevolveCreate,
        kernel: &K,
    ) -> OcadDocument {
        let mut edited = doc.clone();
        apply_revolve_create_with_kernel(
            &mut edited,
            create,
            &mut DocumentHistory::default(),
            kernel,
        )
        .unwrap();
        edited
    }
    test(&|d, c| create(d, c, &MockGeometryKernel::with_analytic_primitives()));
    test(&|d, c| create(d, c, &OcctGeometryKernel::new()));
}

#[test]
fn every_offered_axis_direction_and_angle_matches_independent_measurements() {
    fn run<K: GeometryKernel>(kernel: &K) {
        let base = fixture();
        let state = revolve_creation_state_with_kernel(&base, kernel).unwrap();
        assert_eq!(state.suggested_feature_id, "feature:revolve_1");
        // The rectangle spans v = 0, so it crosses global X; Z is out of plane.
        let names: Vec<_> = state.choices.iter().map(|c| c.axis_name.as_str()).collect();
        assert_eq!(names, ["Global +Y", "Global -Y", "Movable in-plane axis"]);
        for (axis, inner, up) in [
            (global(GlobalAxis::Y, false), 15., true),
            (global(GlobalAxis::Y, true), 15., false),
            (
                RevolveAxis::Datum {
                    feature_id: "feature:revolve_axis".into(),
                },
                10.,
                true,
            ),
        ] {
            for (angle, degrees) in [
                ("turn_angle", 90_f64),
                ("5 deg", 5.),
                ("270 deg", 270.),
                ("360 deg", 360.),
            ] {
                let mut doc = base.clone();
                let before = document_design_state(&doc);
                let mut create = intent(&doc);
                create.axis = axis.clone();
                create.angle = angle.into();
                let sector = Sector {
                    a: inner,
                    b: inner + 10.,
                    h: 20.,
                    t: degrees.to_radians(),
                    origin: [15. - inner, if up { -7. } else { 13. }, 0.],
                    x: [1., 0., 0.],
                    z: [0., if up { 1. } else { -1. }, 0.],
                };
                let plan = plan_revolve_create_with_kernel(&doc, &create, kernel).unwrap();
                assert_eq!(doc, base, "review is read-only");
                assert_eq!(plan.patch.operations.len(), 1);
                assert_eq!(plan.full_turn, degrees == 360.);
                assert!((plan.volume_m3 * 1e9 - sector.volume()).abs() < 1e-6);
                assert!((plan.choice.inner_radius_m * 1000. - inner).abs() < 1e-9);
                assert!((plan.choice.height_m * 1000. - 20.).abs() < 1e-9);

                let mut history = DocumentHistory::default();
                apply_revolve_create_with_kernel(&mut doc, &create, &mut history, kernel).unwrap();
                assert_eq!(doc.sketches, base.sketches);
                assert_eq!(doc.parameters, base.parameters);
                measure(&doc, kernel, &sector);
                let edited = document_design_state(&doc);
                assert!(revolve_creation_state_with_kernel(&doc, kernel)
                    .unwrap()
                    .choices
                    .is_empty());
                history.undo(&mut doc).unwrap();
                assert_eq!(document_design_state(&doc), before);
                history.redo(&mut doc).unwrap();
                assert_eq!(document_design_state(&doc), edited);
            }
        }
    }
    run(&MockGeometryKernel::with_analytic_primitives());
    run(&OcctGeometryKernel::new());
}

#[test]
fn each_global_plane_offers_its_own_axes_and_sweeps_right_handed() {
    both(|create| {
        for (plane, axis, up, x) in [
            (GlobalPlane::XY, GlobalAxis::Y, [0., 1., 0.], [1., 0., 0.]),
            (GlobalPlane::YZ, GlobalAxis::Z, [0., 0., 1.], [0., 1., 0.]),
            (GlobalPlane::XZ, GlobalAxis::Z, [0., 0., 1.], [1., 0., 0.]),
        ] {
            for reversed in [false, true] {
                let mut doc = fixture();
                doc.sketches[0].workplane = Workplane::Global { plane };
                let mut request = intent(&doc);
                request.axis = global(axis, reversed);
                request.angle = "120 deg".into();
                let edited = create(&doc, &request);
                let sign = if reversed { -1. } else { 1. };
                measure(
                    &edited,
                    &OcctGeometryKernel::new(),
                    &Sector {
                        a: 15.,
                        b: 25.,
                        h: 20.,
                        t: 120_f64.to_radians(),
                        origin: up.map(|v: f64| v * if reversed { 13. } else { -7. }),
                        x,
                        z: up.map(|v: f64| v * sign),
                    },
                );
            }
        }
    });
}

#[test]
fn a_datum_axis_and_an_angle_parameter_stay_live() {
    both(|create| {
        let doc = fixture();
        let mut edited = create(&doc, &intent(&doc));
        let node = edited
            .feature_nodes
            .iter()
            .find(|n| n.id == "feature:revolve_1")
            .unwrap();
        let FeatureDefinition::Revolve(def) = &node.definition else {
            panic!("revolve")
        };
        assert_eq!(def.axis_feature.as_deref(), Some("feature:revolve_axis"));
        assert_eq!(def.angle_expr.as_deref(), Some("turn_angle"));
        edited.parameters.set_expr("param:axis_u", "10 mm").unwrap();
        edited
            .parameters
            .set_expr("param:turn_angle", "180 deg")
            .unwrap();
        measure(
            &edited,
            &OcctGeometryKernel::new(),
            &Sector {
                a: 5.,
                b: 15.,
                h: 20.,
                t: PI,
                origin: [10., -7., 0.],
                x: [1., 0., 0.],
                z: [0., 1., 0.],
            },
        );
    });
}

/// The bushing template's own profile goes through the constraint solver, so
/// this covers solved rather than typed-in corners.
#[test]
fn a_constrained_profile_with_parameters_can_be_revolved() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("bushing.ocad.d");
    let path = path.to_str().unwrap();
    opencad_desktop::template::create_revolve_bushing_document(path).unwrap();
    let mut doc = opencad_file::read_ocad(path).unwrap();
    apply_patch_to_document(
        &mut doc,
        &DesignPatch::new(vec![PatchOperation::RemoveFeature {
            id: "feature:revolve_bushing".into(),
        }]),
    )
    .unwrap();
    for (height, outer) in [
        ("20 mm", "25 mm"),
        ("33.3 mm", "27.1 mm"),
        ("200 mm", "25 mm"),
        ("5 mm", "120 mm"),
    ] {
        doc.parameters.set_expr("param:height", height).unwrap();
        doc.parameters
            .set_expr("param:outer_radius", outer)
            .unwrap();
        for native in [false, true] {
            let state = if native {
                revolve_creation_state_with_kernel(&doc, &OcctGeometryKernel::new())
            } else {
                revolve_creation_state_with_kernel(
                    &doc,
                    &MockGeometryKernel::with_analytic_primitives(),
                )
            }
            .unwrap();
            let choice = state
                .choices
                .iter()
                .find(|c| c.axis == global(GlobalAxis::Y, false))
                .unwrap_or_else(|| panic!("{height}/{outer}: {:?}", state.choices));
            let create = RevolveCreate {
                document_id: state.document_id.clone(),
                revision: state.revision.clone(),
                sketch_feature: choice.sketch_feature.clone(),
                profile_ref: choice.profile_ref.clone(),
                axis: choice.axis.clone(),
                angle: "revolve_angle_rad".into(),
                name: "Bushing".into(),
            };
            let plan =
                plan_revolve_create_with_kernel(&doc, &create, &OcctGeometryKernel::new()).unwrap();
            let mm = |v: &str| v.trim_end_matches(" mm").parse::<f64>().unwrap();
            let expected = PI * (mm(outer).powi(2) - 225.) * mm(height);
            assert!((plan.volume_m3 * 1e9 / expected - 1.).abs() < 1e-7);
        }
    }
}

#[test]
fn invalid_requests_refuse_without_touching_source_or_history() {
    fn run<K: GeometryKernel>(kernel: &K) {
        let base = fixture();
        for bad in [
            "document",
            "revision",
            "sketch",
            "profile",
            "axis",
            "datum",
            "unitless",
            "length",
            "parameter",
            "zero",
            "negative",
            "over",
            "blank",
        ] {
            let mut create = intent(&base);
            match bad {
                "document" => create.document_id = "doc:foreign".into(),
                "revision" => create.revision = "stale".into(),
                "sketch" => create.sketch_feature = "feature:revolve_axis".into(),
                "profile" => create.profile_ref = "profile:loop:9".into(),
                "axis" => create.axis = global(GlobalAxis::X, false),
                "datum" => {
                    create.axis = RevolveAxis::Datum {
                        feature_id: SKETCH.into(),
                    }
                }
                "unitless" => create.angle = "90".into(),
                "length" => create.angle = "90 mm".into(),
                "parameter" => create.angle = "axis_u".into(),
                "zero" => create.angle = "0 deg".into(),
                "negative" => create.angle = "-90 deg".into(),
                "over" => create.angle = "361 deg".into(),
                _ => create.name = " ".into(),
            }
            let mut doc = base.clone();
            let mut history = DocumentHistory::default();
            assert!(
                apply_revolve_create_with_kernel(&mut doc, &create, &mut history, kernel).is_err(),
                "{bad}"
            );
            assert_eq!(doc, base, "{bad}");
            assert_eq!(history, DocumentHistory::default(), "{bad}");
        }
        let mut doc = base.clone();
        doc.assertions.push(opencad_core::Assertion::new(
            "assertion:impossible",
            "Too small envelope",
            opencad_core::AssertionSeverity::Required,
            opencad_core::AssertionKind::BoundingBoxWithin {
                max_m: [0.001, 0.001, 0.001],
            },
        ));
        let source = doc.clone();
        let mut history = DocumentHistory::default();
        assert!(
            apply_revolve_create_with_kernel(&mut doc, &intent(&source), &mut history, kernel)
                .is_err()
        );
        assert_eq!(doc, source);
        let mut wire = serde_json::to_value(intent(&base)).unwrap();
        wire["axis"]["origin_m"] = json!([0, 0, 0]);
        assert!(serde_json::from_value::<RevolveCreate>(wire).is_err());
    }
    run(&MockGeometryKernel::with_analytic_primitives());
    run(&OcctGeometryKernel::new());
}

#[test]
fn unsupported_profiles_and_existing_bodies_are_not_offered() {
    let kernel = MockGeometryKernel::with_analytic_primitives();
    let offered = |doc: &OcadDocument| {
        revolve_creation_state_with_kernel(doc, &kernel).map(|state| state.choices.len())
    };
    assert_eq!(offered(&fixture()).unwrap(), 3);

    let mut suppressed = fixture();
    suppressed
        .feature_nodes
        .iter_mut()
        .find(|n| n.id == "feature:revolve_axis")
        .unwrap()
        .suppressed = true;
    assert_eq!(offered(&suppressed).unwrap(), 2, "only the global axes");

    let mut custom = fixture();
    custom.sketches[0].workplane = Workplane::Custom {
        origin: [0.; 3],
        normal: [0., 0., 1.],
        x_axis: [1., 0., 0.],
    };
    assert_eq!(offered(&custom).unwrap(), 0);

    // A visibly skewed outline is not a solver residue.
    let mut skewed = fixture();
    for entity in &mut skewed.sketches[0].entities {
        if let opencad_sketch::SketchEntity::Point(point) = entity {
            if point.base.id.as_str() == "ent:revolve_p2" {
                point.x = opencad_sketch::Coord::Expr(
                    opencad_core::Expression::new("25.00001 mm").unwrap(),
                );
            }
        }
    }
    assert_eq!(offered(&skewed).unwrap(), 0);

    // Moving the datum axis inside the rectangle leaves only the global axes.
    let mut crossing = fixture();
    crossing
        .parameters
        .set_expr("param:axis_u", "20 mm")
        .unwrap();
    assert_eq!(offered(&crossing).unwrap(), 2);

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("bracket.ocad.d");
    opencad_desktop::fixture::write_bracket_fixture_at(&path);
    let state = inspect_document_revolve_creation(path.to_str().unwrap()).unwrap();
    assert!(state.choices.is_empty(), "the part already has a body");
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
        opencad_file::write_ocad(text, &fixture()).unwrap();
        let read = opencad_file::read_ocad(text).unwrap();
        let create = intent(&read);
        let saved = bytes();
        plan_document_revolve_create(text, &create).unwrap();
        assert_eq!(bytes(), saved);
        let result = apply_document_revolve_create(text, &create, None).unwrap();
        let applied = opencad_file::read_ocad(text).unwrap();
        assert!(
            apply_document_revolve_create(text, &create, Some(result.history.history.clone()))
                .is_err(),
            "a stale request cannot be replayed"
        );
        assert_eq!(opencad_file::read_ocad(text).unwrap(), applied);
        let undone =
            opencad_desktop::undo_document_with_history(text, result.history.history).unwrap();
        assert_eq!(
            document_design_state(&opencad_file::read_ocad(text).unwrap()),
            document_design_state(&read)
        );
        opencad_desktop::redo_document_with_history(text, undone.history).unwrap();
        assert_eq!(
            document_design_state(&opencad_file::read_ocad(text).unwrap()),
            document_design_state(&applied)
        );
    }
}

fn set_angle(
    doc: &mut OcadDocument,
    (id, field): (&str, &str),
    expr: &str,
) -> opencad_core::Result<FeatureEditResult> {
    let revision = feature_tree(doc).unwrap().revision;
    let edit = FeatureEdit::SetExpression {
        id: id.into(),
        field: field.into(),
        expr: expr.into(),
    };
    let history = &mut DocumentHistory::default();
    apply_feature_edit_with_kernel(doc, &revision, edit, history, &OcctGeometryKernel::new())
}

fn offered(doc: &OcadDocument, (id, field): (&str, &str)) -> String {
    let tree = feature_tree(doc).unwrap();
    let row = tree.rows.into_iter().find(|r| r.id == id).unwrap();
    let field = row.fields.into_iter().find(|f| f.field == field).unwrap();
    assert!(field.unit_hint.contains("deg"));
    field.expr
}

fn example(name: &str) -> OcadDocument {
    let root = env!("CARGO_MANIFEST_DIR");
    opencad_file::read_ocad(format!("{root}/../../examples/{name}.ocad.d")).unwrap()
}

#[test]
fn a_made_revolve_can_change_its_angle() {
    let kernel = OcctGeometryKernel::new();
    let angle = ("feature:revolve_1", "revolve_angle");
    let mut doc = fixture();
    let create = intent(&doc);
    let history = &mut DocumentHistory::default();
    apply_revolve_create_with_kernel(&mut doc, &create, history, &kernel).unwrap();
    assert_eq!(offered(&doc, angle), "turn_angle");
    for (expr, degrees) in [
        ("120 deg", 120_f64),
        ("turn_angle * 3", 270.),
        ("1 rad", 1_f64.to_degrees()),
        ("360 deg", 360.),
        ("turn_angle", 90.),
    ] {
        set_angle(&mut doc, angle, expr).unwrap();
        assert_eq!(offered(&doc, angle), expr);
        let sector = Sector {
            a: 10.,
            b: 20.,
            h: 20.,
            t: degrees.to_radians(),
            origin: [5., -7., 0.],
            x: [1., 0., 0.],
            z: [0., 1., 0.],
        };
        measure(&doc, &kernel, &sector);
    }
    assert!(
        set_angle(&mut doc, angle, "turn_angle")
            .unwrap()
            .evidence
            .no_op
    );
    let state = document_design_state(&doc);
    for expr in [
        "90", "90 mm", "axis_u", "0 deg", "-90 deg", "361 deg", "missing", "",
    ] {
        assert!(set_angle(&mut doc, angle, expr).is_err(), "{expr}");
    }
    let wrong = ("feature:revolve_1", "draft_angle");
    assert!(set_angle(&mut doc, wrong, "90 deg").is_err());
    assert_eq!(document_design_state(&doc), state);

    // A stored angle without an expression is offered in degrees.
    let node = doc.feature_nodes.iter_mut().find(|n| n.id == angle.0);
    let FeatureDefinition::Revolve(def) = &mut node.unwrap().definition else {
        panic!("revolve");
    };
    (def.angle_rad, def.angle_expr) = (2. * PI, None);
    assert_eq!(offered(&doc, angle), "360 deg");
}

#[test]
fn a_made_draft_can_change_its_angle() {
    let volume = |result: opencad_core::Result<FeatureEditResult>| {
        result.unwrap().evidence.volume_m3.unwrap() * 1e9
    };
    let angle = ("feature:draft", "draft_angle");
    // One 10 x 4 mm side of a 20 x 10 x 4 mm plate leans in, or out if negative.
    let mut plate = example("draft_plate");
    assert_eq!(offered(&plate, angle), "draft_angle");
    // A 30 mm long cylinder of radius 20 mm, its neutral plane in the middle.
    let mut cylinder = example("cylindrical_draft");
    assert_eq!(offered(&cylinder, angle), "draft_angle_rad");
    for degrees in [12_f64, -8., 3.] {
        let (expr, slope) = (format!("{degrees} deg"), degrees.to_radians().tan());
        let actual = volume(set_angle(&mut plate, angle, &expr));
        assert!((actual - (800. - 80. * slope)).abs() < 1e-4, "{actual}");
        let (a, b) = (20. + 15. * slope, 20. - 15. * slope);
        let actual = volume(set_angle(&mut cylinder, angle, &expr));
        let wanted = 10. * PI * (a * a + a * b + b * b);
        assert!(
            (actual - wanted).abs() < 1e-3,
            "{actual} instead of {wanted}"
        );
    }
    for doc in [&mut plate, &mut cylinder] {
        let state = document_design_state(doc);
        for expr in ["5", "5 mm", "0 deg", "46 deg", "-46 deg", "missing"] {
            assert!(set_angle(doc, angle, expr).is_err(), "{expr}");
        }
        assert_eq!(document_design_state(doc), state);
    }
}
