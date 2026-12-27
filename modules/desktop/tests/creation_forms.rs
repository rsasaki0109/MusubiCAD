//! MCAD-P17-070: all creation forms come from one build of the part and match
//! the separate requests (integration test: requires OCCT).
use opencad_desktop::{
    chamfer_creation::*, creation_forms::*, fillet_creation::*, hole_creation::*, loft_creation::*,
    pattern_creation::*, revolve_creation::*, shell_creation::*, sweep_creation::*,
};
use opencad_feature::FeatureRegistry;
use opencad_file::{read_ocad, OcadDocument};
use opencad_geometry::CountingGeometryKernel;
use opencad_kernel_occt::OcctGeometryKernel;
use serde_json::{json, Map, Value};

fn example(name: &str) -> OcadDocument {
    let root = env!("CARGO_MANIFEST_DIR");
    read_ocad(format!("{root}/../../examples/{name}.ocad.d")).unwrap()
}

/// The forms and refusals of eight separate requests, and their kernel calls.
fn separately(doc: &OcadDocument) -> (Value, u64) {
    let kernel = OcctGeometryKernel::new();
    let k = &CountingGeometryKernel::new(&kernel);
    let (mut forms, mut refused) = (Map::new(), Map::new());
    macro_rules! form {
        ($name:literal, $state:ident) => {
            let state = match $state(doc, k) {
                Ok(state) => json!(state),
                Err(error) => {
                    refused.insert($name.into(), json!(error.to_string()));
                    Value::Null
                }
            };
            forms.insert($name.into(), state);
        };
    }
    form!("hole", hole_creation_state_with_kernel);
    form!("revolve", revolve_creation_state_with_kernel);
    form!("fillet", fillet_creation_state_with_kernel);
    form!("chamfer", chamfer_creation_state_with_kernel);
    form!("shell", shell_creation_state_with_kernel);
    form!("pattern", pattern_creation_state_with_kernel);
    form!("loft", loft_creation_state_with_kernel);
    form!("sweep", sweep_creation_state_with_kernel);
    forms.insert("refused".into(), Value::Object(refused));
    (Value::Object(forms), k.call_count())
}

fn together(doc: &OcadDocument) -> (Value, u64) {
    let kernel = OcctGeometryKernel::new();
    let counting = CountingGeometryKernel::new(&kernel);
    let forms = creation_forms_with_kernel(doc, &counting);
    (json!(forms), counting.call_count())
}

/// Forms that offer something to choose.
fn offered(forms: &Value) -> Vec<&str> {
    let some = |form: &&str| {
        ["choices", "faces", "sections", "profiles"]
            .iter()
            .any(|list| {
                forms[*form][*list]
                    .as_array()
                    .is_some_and(|l| !l.is_empty())
            })
    };
    let all = [
        "hole", "revolve", "fillet", "chamfer", "shell", "pattern", "loft", "sweep",
    ];
    all.iter().copied().filter(some).collect()
}

#[test]
fn one_build_gives_the_same_forms() {
    let mut seen = std::collections::BTreeSet::new();
    for name in [
        "native_hole_stock",
        "native_revolve_profile",
        "native_pattern_stock",
        "native_loft_sections",
        "native_sweep_sketches",
        "bracket",
        "robot_joint_actuator",
    ] {
        let doc = example(name);
        let mut model = doc.clone().into_part_model();
        let kernel = OcctGeometryKernel::new();
        let counting = CountingGeometryKernel::new(&kernel);
        model
            .regenerate(
                &counting,
                &FeatureRegistry::with_defaults(),
                Some(&doc.parameters),
                Some(&doc.semantic_refs),
            )
            .unwrap();
        let build = counting.call_count();
        let (wanted, apart) = separately(&doc);
        let (forms, calls) = together(&doc);
        assert_eq!(forms, wanted, "{name}");
        assert_eq!(forms["refused"], json!({}), "{name}");
        // Some forms may need no part at all, but at least four build one.
        assert!(
            calls + 3 * build <= apart,
            "{name}: {calls}, {apart}, {build}"
        );
        seen.extend(offered(&forms).into_iter().map(str::to_string));
    }
    assert_eq!(seen.len(), 8, "{seen:?}");
}

#[test]
fn a_part_that_cannot_be_built_is_tried_once_and_every_form_says_why() {
    let mut doc = example("bracket");
    doc.sketches.clear();
    let (wanted, _) = separately(&doc);
    let (forms, _) = together(&doc);
    assert_eq!(forms, wanted);
    let refused = forms["refused"].as_object().unwrap();
    assert!(refused.contains_key("fillet") && refused.contains_key("sweep"));
}
