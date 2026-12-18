//! Child part reference in an assembly.

use std::path::{Component as PathComponent, Path};

use opencad_core::{ComponentId, DocumentId, OpenCadError, Result};
use serde::{Deserialize, Serialize};

use crate::library::LibraryRef;

/// Whether a component references a part or nested assembly document.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ComponentSourceKind {
    #[default]
    Part,
    Assembly,
    /// Mandatory old-reader refusal for parent-owned child coordinates.
    ArticulatedAssembly,
    /// Mandatory refusal in readers predating parent-context constraints.
    FlexibleAssembly,
    /// A part entry of a project library (ADR-113), named by `library`
    /// instead of `source_path`. Readers predating ADR-113 refuse it.
    LibraryPart,
}

/// Reference to an external part document loaded at regeneration time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Component {
    pub id: ComponentId,
    /// Path to the child `.ocad` / `.ocad.d`, relative to the assembly directory.
    pub source_path: String,
    pub source_doc: DocumentId,
    #[serde(default)]
    pub source_kind: ComponentSourceKind,
    /// Library entry for `LibraryPart` components; absent otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub library: Option<LibraryRef>,
}

impl Component {
    pub fn new(id: ComponentId, source_path: impl Into<String>, source_doc: DocumentId) -> Self {
        Self {
            id,
            source_path: source_path.into(),
            source_doc,
            source_kind: ComponentSourceKind::Part,
            library: None,
        }
    }

    /// A component that names a library entry. `source_doc` must match the
    /// entry's document id in the library manifest.
    pub fn library_part(id: ComponentId, library: LibraryRef, source_doc: DocumentId) -> Self {
        Self {
            id,
            source_path: String::new(),
            source_doc,
            source_kind: ComponentSourceKind::LibraryPart,
            library: Some(library),
        }
    }

    /// Structural rules: a library part names a valid `nickname:entry` and
    /// has an empty `source_path`; every other component has a valid
    /// relative `source_path` and no library reference.
    pub fn validate(&self) -> Result<()> {
        match (&self.source_kind, &self.library) {
            (ComponentSourceKind::LibraryPart, Some(library)) => {
                LibraryRef::parse(&library.to_string()).map_err(|e| {
                    OpenCadError::validation(format!("component '{}': {e}", self.id))
                })?;
                if !self.source_path.is_empty() {
                    return Err(OpenCadError::validation(format!(
                        "library component '{}' must have an empty source_path",
                        self.id
                    )));
                }
                Ok(())
            }
            (ComponentSourceKind::LibraryPart, None) => Err(OpenCadError::validation(format!(
                "library component '{}' has no library reference",
                self.id
            ))),
            (_, Some(_)) => Err(OpenCadError::validation(format!(
                "component '{}' has a library reference but is not a library part",
                self.id
            ))),
            (_, None) => Self::validate_source_path(&self.source_path),
        }
    }

    /// The document-relative path of a path-based component. Library parts
    /// have none; they resolve through the project library table instead.
    pub fn path_source(&self) -> Result<&str> {
        match &self.library {
            Some(library) => Err(OpenCadError::validation(format!(
                "component '{}' is the library part '{library}'; it must be resolved through \
                 the project library table, which this operation does not support yet",
                self.id
            ))),
            None => Ok(&self.source_path),
        }
    }

    /// Validate the lexical form of a child path before it is joined to an
    /// assembly root. Child references are deliberately relative and may not
    /// contain parent/root/prefix components; canonical containment is checked
    /// by the regeneration path once the filesystem entry exists.
    pub fn validate_source_path(source_path: &str) -> Result<()> {
        let normalized = source_path.replace('\\', "/");
        if normalized.trim().is_empty() || normalized.contains('\0') {
            return Err(OpenCadError::validation(
                "component source path must be a non-empty relative path",
            ));
        }
        if normalized.starts_with('/')
            || normalized
                .as_bytes()
                .get(1)
                .is_some_and(|character| *character == b':')
        {
            return Err(OpenCadError::validation(format!(
                "component source path '{source_path}' must be relative"
            )));
        }
        for component in Path::new(&normalized).components() {
            if matches!(
                component,
                PathComponent::ParentDir | PathComponent::RootDir | PathComponent::Prefix(_)
            ) {
                return Err(OpenCadError::validation(format!(
                    "component source path '{source_path}' contains a forbidden path component"
                )));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use opencad_core::{DocumentId, Result};

    #[test]
    fn component_round_trip() -> Result<()> {
        let component = Component::new(
            ComponentId::new("component:bracket")?,
            "parts/bracket.ocad.d",
            DocumentId::new("doc:bracket_001")?,
        );
        let json = serde_json::to_string(&component).expect("serialize");
        let restored: Component = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(component, restored);
        Ok(())
    }

    #[test]
    fn source_path_rejects_absolute_and_parent_paths() {
        assert!(Component::validate_source_path("../outside.ocad.d").is_err());
        assert!(Component::validate_source_path("/tmp/outside.ocad.d").is_err());
        assert!(Component::validate_source_path("C:/outside.ocad.d").is_err());
        assert!(Component::validate_source_path("parts/bracket.ocad.d").is_ok());
    }

    fn library_component() -> Component {
        Component::library_part(
            ComponentId::new("component:screw").expect("id"),
            LibraryRef::parse("fasteners:iso4762_screw").expect("ref"),
            DocumentId::new("doc:iso4762_screw").expect("id"),
        )
    }

    #[test]
    fn library_component_wire_form_and_validation() {
        let component = library_component();
        component.validate().expect("valid");
        let json = serde_json::to_value(&component).expect("serialize");
        assert_eq!(
            json,
            serde_json::json!({
                "id": "component:screw",
                "source_path": "",
                "source_doc": "doc:iso4762_screw",
                "source_kind": "library_part",
                "library": {"nickname": "fasteners", "entry": "iso4762_screw"}
            })
        );
        let restored: Component = serde_json::from_value(json).expect("deserialize");
        assert_eq!(restored, component);
        assert!(component.path_source().is_err());

        // Path components serialize exactly as before (no `library` key).
        let plain = Component::new(
            ComponentId::new("component:bracket").expect("id"),
            "parts/bracket.ocad.d",
            DocumentId::new("doc:bracket_001").expect("id"),
        );
        assert!(!serde_json::to_string(&plain)
            .expect("json")
            .contains("library"));
        assert_eq!(plain.path_source().expect("path"), "parts/bracket.ocad.d");

        let mut with_path = library_component();
        with_path.source_path = "parts/screw.ocad.d".into();
        assert!(with_path.validate().is_err());
        let mut no_ref = library_component();
        no_ref.library = None;
        assert!(no_ref.validate().is_err());
        let mut wrong_kind = library_component();
        wrong_kind.source_kind = ComponentSourceKind::Part;
        assert!(wrong_kind.validate().is_err());
        let mut bad_name = library_component();
        bad_name.library = Some(LibraryRef {
            nickname: "Bad Name".into(),
            entry: "x".into(),
        });
        assert!(bad_name.validate().is_err());
    }

    #[test]
    fn assembly_schema_matches_the_library_component_contract() {
        let schema: serde_json::Value =
            serde_json::from_str(include_str!("../../../schemas/ocad.assembly.schema.json"))
                .expect("schema");
        let component = &schema["$defs"]["component"];
        let kinds = component["properties"]["source_kind"]["enum"]
            .as_array()
            .expect("enum");
        for kind in [
            ComponentSourceKind::Part,
            ComponentSourceKind::Assembly,
            ComponentSourceKind::ArticulatedAssembly,
            ComponentSourceKind::FlexibleAssembly,
            ComponentSourceKind::LibraryPart,
        ] {
            assert!(kinds.contains(&serde_json::to_value(kind).expect("kind")));
        }
        let library = &component["properties"]["library"];
        assert_eq!(
            library["required"],
            serde_json::json!(["nickname", "entry"])
        );
        assert_eq!(
            library["properties"]["entry"]["pattern"],
            serde_json::json!("^[a-z0-9_]{1,64}$")
        );
        assert_eq!(
            component["if"]["properties"]["source_kind"]["const"],
            serde_json::json!("library_part")
        );
        assert_eq!(
            component["then"]["required"],
            serde_json::json!(["library"])
        );
        let overrides = &schema["$defs"]["instance"]["properties"]["parameter_overrides"];
        assert_eq!(
            overrides["maxProperties"],
            serde_json::json!(crate::library::MAX_PARAMETER_OVERRIDES)
        );
        assert_eq!(
            overrides["propertyNames"]["pattern"],
            serde_json::json!("^[a-z0-9_]{1,64}$")
        );
    }

    /// A reader that predates ADR-113 has no `library_part` variant, so it
    /// refuses the component instead of loading it without its library.
    #[test]
    fn readers_predating_libraries_refuse_library_components() {
        #[derive(Debug, Deserialize)]
        #[serde(rename_all = "snake_case")]
        #[allow(dead_code)]
        enum PreLibraryKind {
            Part,
            Assembly,
            ArticulatedAssembly,
            FlexibleAssembly,
        }
        #[derive(Debug, Deserialize)]
        #[allow(dead_code)]
        struct PreLibraryComponent {
            id: String,
            source_path: String,
            source_doc: String,
            #[serde(default)]
            source_kind: Option<PreLibraryKind>,
        }
        let json = serde_json::to_string(&library_component()).expect("json");
        let error = serde_json::from_str::<PreLibraryComponent>(&json).expect_err("refused");
        assert!(error.to_string().contains("library_part"), "{error}");
    }
}
