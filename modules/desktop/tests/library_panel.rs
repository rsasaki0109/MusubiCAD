//! MCAD-P19-002: the read-only part library panel state (ADR-114).

use std::path::PathBuf;

use opencad_desktop::libraries::inspect_libraries;

fn example(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples")
        .join(name)
}

#[test]
fn fastened_plate_lists_the_screw_entry_and_its_four_instances() {
    let panel = inspect_libraries(&example("fastened_plate.ocad.d")).unwrap();
    assert!(panel.unavailable.is_none());
    assert_eq!(panel.revision.len(), 64);
    assert_eq!(panel.libraries.len(), 1);
    assert_eq!(panel.libraries[0].nickname, "fasteners");
    assert!(panel.libraries[0].pin_ok);
    let references: Vec<_> = panel.entries.iter().map(|e| e.reference.as_str()).collect();
    assert_eq!(references, ["fasteners:iso4762_screw"]);
    assert!(panel.entries[0].pin_ok);
    let exposed: Vec<_> = panel.entries[0]
        .entry
        .exposed_parameters
        .iter()
        .map(|p| p.name.as_str())
        .collect();
    assert_eq!(exposed, ["length", "nominal_d"]);

    // The plate is an ordinary part, so only the screw component is listed.
    assert_eq!(panel.components.len(), 1);
    let screws = &panel.components[0];
    assert_eq!(screws.component, "component:screw");
    assert_eq!(screws.reference, "fasteners:iso4762_screw");
    let ids: Vec<_> = screws
        .instances
        .iter()
        .map(|i| i.instance.as_str())
        .collect();
    assert_eq!(
        ids,
        [
            "instance:screw_1",
            "instance:screw_2",
            "instance:screw_3",
            "instance:screw_4"
        ]
    );
    let overridden: Vec<_> = screws
        .instances
        .iter()
        .filter(|i| i.parameter_overrides.get("length").map(String::as_str) == Some("12 mm"))
        .map(|i| i.instance.as_str())
        .collect();
    assert_eq!(overridden.len(), 2);
}

#[test]
fn library_brackets_reports_the_thickness_override() {
    let panel = inspect_libraries(&example("library_brackets.ocad.d")).unwrap();
    assert!(panel.entries.iter().any(|e| e.reference == "basic:bracket"));
    let brackets = &panel.components[0];
    assert_eq!(brackets.reference, "basic:bracket");
    assert_eq!(brackets.instances.len(), 2);
    assert!(brackets.instances[0].parameter_overrides.is_empty());
    assert_eq!(
        brackets.instances[1].parameter_overrides["thickness"],
        "12 mm"
    );
}

#[test]
fn inspection_is_deterministic_and_serializes_stably() {
    let path = example("fastened_plate.ocad.d");
    let a = serde_json::to_string(&inspect_libraries(&path).unwrap()).unwrap();
    let b = serde_json::to_string(&inspect_libraries(&path).unwrap()).unwrap();
    assert_eq!(a, b);
}

#[test]
fn assembly_without_a_library_table_gives_an_empty_catalogue() {
    let panel = inspect_libraries(&example("assembly_two_brackets.ocad.d")).unwrap();
    assert!(panel
        .unavailable
        .as_deref()
        .is_some_and(|reason| reason.contains("musubicad-lib-table.json")));
    assert!(panel.libraries.is_empty());
    assert!(panel.entries.is_empty());
    assert!(panel.components.is_empty());
}

#[test]
fn part_documents_are_refused() {
    let err = inspect_libraries(&example("bracket.ocad.d")).unwrap_err();
    assert!(err.to_string().contains("not an assembly"), "{err}");
}
