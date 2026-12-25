//! ADR-124 placement, live source, refusal and file/history acceptance
//! (integration test: requires OCCT).
use opencad_ai::{DesignPatch, PatchOperation};
use opencad_core::{DocumentId, DocumentMetadata};
use opencad_desktop::{editor::*, plane_creation::*};
use opencad_file::{apply_patch_to_document, document_design_state, DocumentHistory, OcadDocument};
use opencad_kernel_occt::OcctGeometryKernel;
use opencad_sketch::GlobalPlane;

enum Base {
    Global(GlobalPlane),
    Datum(&'static str),
}

fn empty() -> OcadDocument {
    OcadDocument::new(DocumentMetadata::new(
        DocumentId::new("doc:native_loft_sections").unwrap(),
        "Sections",
    ))
}

fn fixture() -> OcadDocument {
    let mut doc = empty();
    let patch: DesignPatch = serde_json::from_str(include_str!(
        "../../../examples/agent/create_native_loft_sections_patch.json"
    ))
    .unwrap();
    apply_patch_to_document(&mut doc, &patch).unwrap();
    doc
}

fn request(doc: &OcadDocument, base: Base, offset: &str) -> PlaneCreate {
    let (plane, datum_plane) = match base {
        Base::Global(plane) => (Some(plane), None),
        Base::Datum(id) => (None, Some(id.into())),
    };
    PlaneCreate {
        document_id: doc.metadata.id.as_str().into(),
        revision: feature_tree(doc).unwrap().revision,
        plane,
        datum_plane,
        offset_expr: offset.into(),
        name: "Offset plane".into(),
    }
}

fn add(doc: &mut OcadDocument, base: Base, offset: &str) {
    let asked = request(doc, base, offset);
    let kernel = OcctGeometryKernel::new();
    apply_plane_create_with_kernel(doc, &asked, &mut DocumentHistory::default(), &kernel).unwrap();
}

fn assert_frame(doc: &OcadDocument, id: &str, origin_mm: [f64; 3], normal: [f64; 3]) {
    let state = plane_creation_state_with_kernel(doc, &OcctGeometryKernel::new()).unwrap();
    let frame = &state
        .datum_planes
        .iter()
        .find(|c| c.feature_id == id)
        .unwrap()
        .frame;
    for i in 0..3 {
        assert!(
            (frame.origin_m[i] * 1e3 - origin_mm[i]).abs() < 1e-9,
            "{frame:?}"
        );
        assert!((frame.normal[i] - normal[i]).abs() < 1e-12, "{frame:?}");
    }
}

#[test]
fn an_empty_part_gets_planes_on_every_side() {
    use GlobalPlane::{XY, XZ, YZ};
    let mut doc = empty();
    add(&mut doc, Base::Global(XY), "20 mm");
    add(&mut doc, Base::Global(XZ), "-1.5 cm");
    add(&mut doc, Base::Global(YZ), "0.01 m");
    add(&mut doc, Base::Datum("feature:plane_1"), "-50 mm");
    assert_frame(&doc, "feature:plane_1", [0., 0., 20.], [0., 0., 1.]);
    assert_frame(&doc, "feature:plane_2", [0., 15., 0.], [0., -1., 0.]);
    assert_frame(&doc, "feature:plane_3", [10., 0., 0.], [1., 0., 0.]);
    assert_frame(&doc, "feature:plane_4", [0., 0., -30.], [0., 0., 1.]);
}

#[test]
fn a_parameter_moves_the_plane_and_one_feature_is_appended() {
    let mut doc = fixture();
    let before = doc.clone();
    add(&mut doc, Base::Datum("feature:top_plane"), "mid_height * 2");
    assert_frame(&doc, "feature:plane_1", [0., 0., 70.], [0., 0., 1.]);
    let mut rest = doc.feature_nodes.clone();
    rest.retain(|n| n.id != "feature:plane_1");
    assert_eq!(rest, before.feature_nodes);
    assert_eq!(doc.feature_nodes.len(), rest.len() + 1);
    assert_eq!(doc.sketches, before.sketches);
    assert_eq!(doc.semantic_refs, before.semantic_refs);
    for (id, expr) in [("mid_height", "16 mm"), ("top_height", "50 mm")] {
        let patch = DesignPatch::new(vec![PatchOperation::SetParameter {
            id: format!("param:{id}"),
            expr: expr.into(),
        }]);
        apply_patch_to_document(&mut doc, &patch).unwrap();
    }
    assert_frame(&doc, "feature:plane_1", [0., 0., 82.], [0., 0., 1.]);
}

#[test]
fn bad_requests_refuse_without_changes() {
    let mut doc = fixture();
    let base = doc.clone();
    let good = request(&doc, Base::Datum("feature:top_plane"), "20 mm");
    let bad = |change: &dyn Fn(&mut PlaneCreate)| {
        let mut asked = good.clone();
        change(&mut asked);
        asked
    };
    let cases = [
        bad(&|c| c.document_id = "doc:other".into()),
        bad(&|c| c.revision = "stale".into()),
        bad(&|c| c.name = " ".into()),
        bad(&|c| c.plane = Some(GlobalPlane::XY)),
        bad(&|c| c.datum_plane = None),
        bad(&|c| c.datum_plane = Some("feature:block_low".into())),
        bad(&|c| c.offset_expr = "0 mm".into()),
        bad(&|c| c.offset_expr = "mid_height - 15 mm".into()),
        bad(&|c| c.offset_expr = "20".into()),
        bad(&|c| c.offset_expr = "20 deg".into()),
        bad(&|c| c.offset_expr = "absent".into()),
    ];
    for asked in cases {
        let mut history = DocumentHistory::default();
        let kernel = OcctGeometryKernel::new();
        let result = apply_plane_create_with_kernel(&mut doc, &asked, &mut history, &kernel);
        assert!(result.is_err(), "{asked:?}");
        assert_eq!(doc, base);
        assert_eq!(history, DocumentHistory::default());
    }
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
        let create = request(&read, Base::Datum("feature:top_plane"), "mid_height");
        let saved = bytes();
        plan_document_plane_create(text, &create).unwrap();
        assert_eq!(bytes(), saved);
        let result = apply_document_plane_create(text, &create, None).unwrap();
        let applied = opencad_file::read_ocad(text).unwrap();
        assert!(
            apply_document_plane_create(text, &create, Some(result.history.history.clone()))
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
