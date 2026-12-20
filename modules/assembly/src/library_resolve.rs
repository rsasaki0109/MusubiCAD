//! Resolution of `LibraryPart` components for regeneration (ADR-113,
//! MCAD-P18-004).
//!
//! A [`LibraryResolver`] holds an explicit project root and library table.
//! Resolving a component goes nickname → table entry (pin checked) →
//! manifest entry (document identity checked) → contained entry directory
//! (every file verified against its checksum). Only then does regeneration
//! hand the path to the caller's `load_child`, exactly as for a path
//! component.
//!
//! A resolver is a snapshot for one regeneration: each library is pinned and
//! hashed once, then reused for every instance, so all instances of a library
//! see the same revision.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use opencad_core::{DocumentId, OpenCadError, Result};
use opencad_graph::ParamGraph;

use crate::component::{Component, ComponentSourceKind};
use crate::library::{
    ExposedParameter, LibraryRef, LibraryRevision, LibraryTable, LIBRARY_TABLE_FILE,
};
use crate::library_pin::{resolve_pinned_library, FsLibrarySource, PinnedLibrary};

/// Where a regenerated leaf came from when its component is a library part.
///
/// `(reference, revision, parameter_overrides)` identifies the leaf's
/// geometry: two leaves that differ in any of them are different parts, for
/// any cache or BOM grouping built on top of regeneration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LibraryLeafSource {
    pub reference: LibraryRef,
    pub revision: LibraryRevision,
    /// The instance's overrides, sorted by name.
    pub parameter_overrides: BTreeMap<String, String>,
}

/// A library entry resolved to a verified document directory.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedLibraryEntry {
    pub reference: LibraryRef,
    pub revision: LibraryRevision,
    pub document: DocumentId,
    /// Canonical path of the expanded entry directory.
    pub path: PathBuf,
    /// The entry's public interface; only these may be overridden.
    pub exposed_parameters: Vec<ExposedParameter>,
    /// The manifest's human-readable entry description (BOM lines carry it).
    pub description: String,
}

impl ResolvedLibraryEntry {
    /// Apply an instance's overrides to a loaded copy of the entry's
    /// parameters. Each name must be exposed by the entry and present in the
    /// document; each value must be an explicit literal admitted by the
    /// exposed unit kind and allowed set or range. The library files are
    /// never changed; only `parameters` (the caller's copy) is.
    pub fn apply_parameter_overrides(
        &self,
        overrides: &BTreeMap<String, String>,
        parameters: &mut ParamGraph,
    ) -> Result<()> {
        crate::library::validate_parameter_overrides(overrides)?;
        for (name, value) in overrides {
            let context = |e: OpenCadError| {
                OpenCadError::validation(format!(
                    "override '{name}' = '{value}' on library entry '{}': {e}",
                    self.reference
                ))
            };
            let exposed = self
                .exposed_parameters
                .iter()
                .find(|p| p.name == *name)
                .ok_or_else(|| {
                    context(OpenCadError::validation(
                        "the entry does not expose this parameter",
                    ))
                })?;
            exposed.admits(value).map_err(context)?;
            let id = parameters
                .find_by_name(name)
                .map(|p| p.id.clone())
                .ok_or_else(|| {
                    context(OpenCadError::validation(
                        "the entry document has no parameter with this name",
                    ))
                })?;
            parameters.set_expr(&id, value.trim()).map_err(context)?;
        }
        Ok(())
    }
}

/// Resolves library components against one project's pinned library table.
#[derive(Debug)]
pub struct LibraryResolver {
    source: FsLibrarySource,
    table: LibraryTable,
    pinned: RefCell<BTreeMap<String, PinnedLibrary>>,
    verified: RefCell<BTreeMap<LibraryRef, ResolvedLibraryEntry>>,
}

impl LibraryResolver {
    /// `project_root` must exist; `table` is validated here.
    pub fn new(project_root: &Path, table: LibraryTable) -> Result<Self> {
        table.validate()?;
        Ok(Self {
            source: FsLibrarySource::new(project_root)?,
            table,
            pinned: RefCell::new(BTreeMap::new()),
            verified: RefCell::new(BTreeMap::new()),
        })
    }

    /// Read `<project_root>/musubicad-lib-table.json`. The caller decides the
    /// project root; nothing searches parent directories.
    pub fn load(project_root: &Path) -> Result<Self> {
        let path = project_root.join(LIBRARY_TABLE_FILE);
        let text = fs::read_to_string(&path).map_err(|err| {
            OpenCadError::not_found(format!(
                "library table '{}' is not readable: {err}",
                path.display()
            ))
        })?;
        Self::new(project_root, LibraryTable::from_json(&text)?)
    }

    /// [`Self::load`] when `<project_root>/musubicad-lib-table.json` exists,
    /// otherwise `None` (library components then fail per instance). The
    /// caller still chooses the root; nothing searches parent directories.
    pub fn load_if_present(project_root: &Path) -> Result<Option<Self>> {
        if project_root.join(LIBRARY_TABLE_FILE).is_file() {
            Self::load(project_root).map(Some)
        } else {
            Ok(None)
        }
    }

    pub fn project_root(&self) -> &Path {
        self.source.root()
    }

    pub fn table(&self) -> &LibraryTable {
        &self.table
    }

    /// Resolve a `LibraryPart` component to its verified entry directory.
    pub fn resolve(&self, component: &Component) -> Result<ResolvedLibraryEntry> {
        let reference = match (&component.source_kind, &component.library) {
            (ComponentSourceKind::LibraryPart, Some(reference)) => reference,
            _ => {
                return Err(OpenCadError::validation(format!(
                    "component '{}' is not a library part",
                    component.id
                )))
            }
        };
        let resolved = self.resolve_reference(reference)?;
        if resolved.document != component.source_doc {
            return Err(OpenCadError::validation(format!(
                "component '{}' expects document '{}' but library entry '{reference}' is '{}'",
                component.id, component.source_doc, resolved.document
            )));
        }
        Ok(resolved)
    }

    /// Resolve `nickname:entry` without a component (for tools and checks).
    pub fn resolve_reference(&self, reference: &LibraryRef) -> Result<ResolvedLibraryEntry> {
        if let Some(found) = self.verified.borrow().get(reference) {
            return Ok(found.clone());
        }
        let library = self.pinned_library(&reference.nickname)?;
        let entry = library.manifest.entry(&reference.entry).ok_or_else(|| {
            OpenCadError::not_found(format!(
                "library '{}' has no entry '{}'",
                reference.nickname, reference.entry
            ))
        })?;
        let context = |e: OpenCadError| e.with_context(format!("library entry '{reference}'"));
        let path = self
            .source
            .entry_dir(&library.path, &entry.path)
            .map_err(context)?;
        self.source
            .verify_entry_files(&library.path, &entry.path)
            .map_err(context)?;
        let resolved = ResolvedLibraryEntry {
            reference: reference.clone(),
            revision: library.revision.clone(),
            document: entry.document.clone(),
            path,
            exposed_parameters: entry.exposed_parameters.clone(),
            description: entry.description.clone(),
        };
        self.verified
            .borrow_mut()
            .insert(reference.clone(), resolved.clone());
        Ok(resolved)
    }

    fn pinned_library(&self, nickname: &str) -> Result<PinnedLibrary> {
        if let Some(library) = self.pinned.borrow().get(nickname) {
            return Ok(library.clone());
        }
        let library = resolve_pinned_library(&self.source, &self.table, nickname)?;
        self.pinned
            .borrow_mut()
            .insert(nickname.to_string(), library.clone());
        Ok(library)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::instance::{Instance, Placement};
    use crate::library::LIBRARY_TABLE_SCHEMA;
    use crate::library_pin::compute_library_revision;
    use crate::model::AssemblyModel;
    use crate::regen::{
        regenerate_assembly, regenerate_assembly_with_libraries, ChildPart, InstanceRegenStatus,
        ResolvedChild,
    };
    use opencad_core::{sha256_hex, ComponentId, InstanceId};
    use opencad_feature::{bracket_with_hole, FeatureRegistry};
    use opencad_geometry::{GeometryKernel, MockGeometryKernel, RigidTransform};

    const SPACER_DOC: &str = "doc:spacer";

    fn write(path: &Path, text: &str) {
        fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        fs::write(path, text).expect("write");
    }

    /// Write an expanded entry whose checksums.json lists every file.
    fn write_entry(dir: &Path, files: &[(&str, &str)]) {
        let mut sums = serde_json::Map::new();
        for (name, text) in files {
            write(&dir.join(name), text);
            sums.insert((*name).to_string(), sha256_hex(text.as_bytes()).into());
        }
        let checksums = serde_json::json!({"algorithm": "sha256", "files": sums});
        write(&dir.join("checksums.json"), &checksums.to_string());
    }

    /// Project root with one library `basic` holding the part entry `spacer`.
    /// Returns the project and the table pinned to the current content.
    fn project() -> (tempfile::TempDir, LibraryTable) {
        let dir = tempfile::tempdir().expect("tempdir");
        let lib = dir.path().join("libs/basic");
        write(
            &lib.join("library.ocad-lib.json"),
            &format!(
                r#"{{"schema":"musubicad.library/1","name":"basic","entries":[
                {{"entry":"spacer","path":"spacer.ocad.d","document":"{SPACER_DOC}",
                  "exposed_parameters":[
                    {{"name":"thickness","unit":"length","min":"4 mm","max":"12 mm"}},
                    {{"name":"hole_diameter","unit":"length","allowed":["8 mm","10 mm"]}},
                    {{"name":"ghost","unit":"length","min":"1 mm","max":"2 mm"}}]}}]}}"#
            ),
        );
        write_entry(
            &lib.join("spacer.ocad.d"),
            &[
                ("document.ocad.json", "{\"id\":\"spacer\"}"),
                ("graph/features.json", "[]"),
            ],
        );
        let table = pinned_table(dir.path());
        (dir, table)
    }

    fn pinned_table(root: &Path) -> LibraryTable {
        let source = FsLibrarySource::new(root).expect("source");
        let (_, revision) = compute_library_revision(&source, "libs/basic").expect("revision");
        table_with(revision.as_str())
    }

    fn table_with(revision: &str) -> LibraryTable {
        LibraryTable::from_json(&format!(
            r#"{{"schema":"{LIBRARY_TABLE_SCHEMA}","libraries":[{{"nickname":"basic","path":"libs/basic","revision":"{revision}"}}]}}"#
        ))
        .expect("table")
    }

    fn library_component(id: &str, entry: &str, doc: &str) -> Component {
        Component::library_part(
            ComponentId::new(id).expect("id"),
            LibraryRef::parse(&format!("basic:{entry}")).expect("ref"),
            DocumentId::new(doc).expect("id"),
        )
    }

    fn instance(component: &str, id: &str, x: f64) -> Instance {
        let mut placement = Placement::identity();
        placement.transform = RigidTransform::from_translation([x, 0.0, 0.0]);
        Instance::new(
            InstanceId::new(id).expect("id"),
            ComponentId::new(component).expect("id"),
            placement,
            id,
        )
    }

    fn assembly(components: Vec<Component>, instances: Vec<Instance>) -> AssemblyModel {
        AssemblyModel {
            components,
            instances,
            mates: Vec::new(),
            connectors: Vec::new(),
            patterns: Vec::new(),
            joints: Vec::new(),
            exploded_views: Vec::new(),
            couplings: Vec::new(),
        }
    }

    fn spacer_assembly() -> AssemblyModel {
        assembly(
            vec![library_component("component:spacer", "spacer", SPACER_DOC)],
            vec![
                instance("component:spacer", "instance:spacer_a", 0.0),
                instance("component:spacer", "instance:spacer_b", 0.1),
            ],
        )
    }

    fn part(doc: &str) -> ResolvedChild {
        ResolvedChild::Part(Box::new(ChildPart {
            doc_id: DocumentId::new(doc).expect("id"),
            parameters: opencad_graph::bracket_parameters(),
            part: bracket_with_hole().expect("model"),
            semantic_refs: Vec::new(),
        }))
    }

    fn regen(
        root: &Path,
        model: &AssemblyModel,
        libraries: Option<&LibraryResolver>,
        load: &mut dyn FnMut(&Path) -> Result<ResolvedChild>,
    ) -> Result<crate::regen::AssemblyRegenReport> {
        regenerate_assembly_with_libraries(
            model,
            &DocumentId::new("doc:spacer_stack").expect("id"),
            root,
            &MockGeometryKernel::new(),
            &FeatureRegistry::with_defaults(),
            load,
            libraries,
        )
    }

    fn failures(report: &crate::regen::AssemblyRegenReport) -> Vec<String> {
        report
            .instances
            .iter()
            .filter_map(|i| match &i.status {
                InstanceRegenStatus::Failed(message) => Some(message.clone()),
                InstanceRegenStatus::Ok => None,
            })
            .collect()
    }

    #[test]
    fn library_parts_regenerate_through_the_pinned_table() {
        let (dir, table) = project();
        let revision = table.libraries[0].revision.clone();
        let resolver = LibraryResolver::new(dir.path(), table).expect("resolver");
        let mut loaded = Vec::new();
        let report = regen(
            dir.path(),
            &spacer_assembly(),
            Some(&resolver),
            &mut |path: &Path| {
                loaded.push(path.to_path_buf());
                Ok(part(SPACER_DOC))
            },
        )
        .expect("regen");
        assert_eq!(report.successful_instances, 2, "{:?}", failures(&report));
        let entry = fs::canonicalize(dir.path().join("libs/basic/spacer.ocad.d")).expect("canon");
        assert_eq!(loaded, vec![entry.clone(), entry]);
        assert_eq!(report.scene.leaves.len(), 2);
        for leaf in &report.scene.leaves {
            let library = leaf.library.as_ref().expect("library leaf");
            assert_eq!(library.reference.to_string(), "basic:spacer");
            assert_eq!(library.revision, revision);
        }
        // The two instances are placed independently.
        let bounds = report.scene.bounding_box.expect("bounds");
        assert!(bounds.max[0] - bounds.min[0] > 0.1);
    }

    #[test]
    fn library_parts_fail_per_instance_without_a_table_or_with_a_stale_pin() {
        let (dir, table) = project();
        let model = spacer_assembly();
        let before = model.clone();

        let report = regenerate_assembly(
            &model,
            &DocumentId::new("doc:spacer_stack").expect("id"),
            dir.path(),
            &MockGeometryKernel::new(),
            &FeatureRegistry::with_defaults(),
            &mut |_: &Path| Ok(part(SPACER_DOC)),
        )
        .expect("regen");
        assert_eq!(report.successful_instances, 0);
        assert!(failures(&report)[0].contains("no project library table"));

        let current = table.libraries[0].revision.as_str().to_string();
        let stale = table_with(&format!("sha256:{}", "0".repeat(64)));
        let resolver = LibraryResolver::new(dir.path(), stale).expect("resolver");
        let report = regen(dir.path(), &model, Some(&resolver), &mut |_: &Path| {
            Ok(part(SPACER_DOC))
        })
        .expect("regen");
        assert_eq!(report.successful_instances, 0);
        let message = &failures(&report)[0];
        assert!(
            message.contains(&current) && message.contains("re-pin"),
            "{message}"
        );
        assert_eq!(
            model, before,
            "a failed library child leaves the model unchanged"
        );
    }

    #[test]
    fn crlf_checkouts_of_entry_json_still_verify() {
        // Git with core.autocrlf (Windows) rewrites LF to CRLF in JSON. Entry
        // files are checked like document checksums, so they still verify,
        // while a real content change is still refused.
        let (dir, _) = project();
        let entry = dir.path().join("libs/basic/spacer.ocad.d");
        let files = [
            ("document.ocad.json", "{\n  \"id\": \"spacer\"\n}\n"),
            ("graph/features.json", "[\n]\n"),
        ];
        write_entry(&entry, &files);
        let table = pinned_table(dir.path());
        for (name, text) in files {
            write(&entry.join(name), &text.replace('\n', "\r\n"));
        }
        let resolver = LibraryResolver::new(dir.path(), table).expect("resolver");
        let reference = LibraryRef::parse("basic:spacer").expect("ref");
        resolver
            .resolve_reference(&reference)
            .expect("CRLF JSON verifies");
        write(&entry.join("graph/features.json"), "[\r\n1\r\n]\r\n");
        let fresh = LibraryResolver::new(dir.path(), pinned_table(dir.path())).expect("resolver");
        assert!(fresh.resolve_reference(&reference).is_err());
    }

    #[test]
    fn tampered_entry_files_are_refused_before_loading() {
        let (dir, table) = project();
        // Edit a document file without touching checksums.json: the pin
        // still matches, but the file no longer matches its checksum.
        write(
            &dir.path()
                .join("libs/basic/spacer.ocad.d/graph/features.json"),
            "[1]",
        );
        let resolver = LibraryResolver::new(dir.path(), table).expect("resolver");
        let mut loads = 0;
        let report = regen(
            dir.path(),
            &spacer_assembly(),
            Some(&resolver),
            &mut |_: &Path| {
                loads += 1;
                Ok(part(SPACER_DOC))
            },
        )
        .expect("regen");
        assert_eq!(loads, 0, "nothing is loaded from a tampered entry");
        let message = &failures(&report)[0];
        assert!(message.contains("does not match its checksum"), "{message}");
    }

    #[test]
    fn library_identity_is_checked_against_manifest_and_loaded_document() {
        let (dir, table) = project();
        let resolver = LibraryResolver::new(dir.path(), table).expect("resolver");

        // The component names a different document than the manifest entry.
        let wrong_doc = assembly(
            vec![library_component("component:spacer", "spacer", "doc:other")],
            vec![instance("component:spacer", "instance:a", 0.0)],
        );
        let report = regen(dir.path(), &wrong_doc, Some(&resolver), &mut |_: &Path| {
            Ok(part("doc:other"))
        })
        .expect("regen");
        let message = &failures(&report)[0];
        assert!(
            message.contains("doc:other") && message.contains(SPACER_DOC),
            "{message}"
        );

        // The entry directory holds a different document than the manifest says.
        let report = regen(
            dir.path(),
            &spacer_assembly(),
            Some(&resolver),
            &mut |_: &Path| Ok(part("doc:impostor")),
        )
        .expect("regen");
        assert!(failures(&report)[0].contains("doc:impostor"));

        // Unknown entries and nicknames are reported per instance.
        let missing = assembly(
            vec![library_component("component:nut", "nut", "doc:nut")],
            vec![instance("component:nut", "instance:a", 0.0)],
        );
        let report = regen(dir.path(), &missing, Some(&resolver), &mut |_: &Path| {
            Ok(part("doc:nut"))
        })
        .expect("regen");
        assert!(failures(&report)[0].contains("no entry 'nut'"));
    }

    #[test]
    fn library_entries_must_be_parts_so_they_cannot_form_cycles() {
        let (dir, table) = project();
        let resolver = LibraryResolver::new(dir.path(), table).expect("resolver");
        // Even if an entry directory held an assembly (for example the
        // consuming assembly itself), it is refused instead of recursed into.
        let model = spacer_assembly();
        let report = regen(dir.path(), &model, Some(&resolver), &mut |_: &Path| {
            Ok(ResolvedChild::Assembly {
                model: Box::new(spacer_assembly()),
                doc_id: DocumentId::new(SPACER_DOC).expect("id"),
            })
        })
        .expect("regen");
        assert_eq!(report.successful_instances, 0);
        assert!(failures(&report)[0].contains("must be part documents"));
    }

    #[test]
    fn two_components_cannot_name_the_same_library_entry() {
        let (dir, table) = project();
        let resolver = LibraryResolver::new(dir.path(), table).expect("resolver");
        let twice = assembly(
            vec![
                library_component("component:a", "spacer", SPACER_DOC),
                library_component("component:b", "spacer", SPACER_DOC),
            ],
            vec![
                instance("component:a", "instance:a", 0.0),
                instance("component:b", "instance:b", 0.1),
            ],
        );
        let error = regen(dir.path(), &twice, Some(&resolver), &mut |_: &Path| {
            Ok(part(SPACER_DOC))
        })
        .expect_err("duplicate");
        assert!(error.to_string().contains("same child document"), "{error}");

        // A path component pointing at the entry directory is the same document.
        let mixed = assembly(
            vec![
                library_component("component:a", "spacer", SPACER_DOC),
                Component::new(
                    ComponentId::new("component:b").expect("id"),
                    "libs/basic/spacer.ocad.d",
                    DocumentId::new(SPACER_DOC).expect("id"),
                ),
            ],
            vec![instance("component:a", "instance:a", 0.0)],
        );
        let error = regen(dir.path(), &mixed, Some(&resolver), &mut |_: &Path| {
            Ok(part(SPACER_DOC))
        })
        .expect_err("duplicate");
        assert!(error.to_string().contains("same child document"), "{error}");
    }

    fn with_overrides(mut instance: Instance, overrides: &[(&str, &str)]) -> Instance {
        instance.parameter_overrides = overrides
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        instance
    }

    fn leaf_volume(report: &crate::regen::AssemblyRegenReport, instance: &str) -> f64 {
        let leaf = report
            .scene
            .leaves
            .iter()
            .find(|l| l.instance_path[0].as_str() == instance)
            .expect("leaf");
        MockGeometryKernel::new()
            .mass_properties(&leaf.body, 1000.0)
            .expect("mass")
            .volume_m3
    }

    #[test]
    fn overrides_give_each_instance_its_own_geometry() {
        let (dir, table) = project();
        let resolver = LibraryResolver::new(dir.path(), table).expect("resolver");
        let model = assembly(
            vec![library_component("component:spacer", "spacer", SPACER_DOC)],
            vec![
                instance("component:spacer", "instance:default", 0.0),
                with_overrides(
                    instance("component:spacer", "instance:thick", 0.1),
                    &[("thickness", "12 mm")],
                ),
                with_overrides(
                    instance("component:spacer", "instance:thick_again", 0.2),
                    &[("thickness", "1.2 cm")],
                ),
            ],
        );
        model
            .validate(&DocumentId::new("doc:spacer_stack").expect("id"))
            .expect("valid");
        let report = regen(dir.path(), &model, Some(&resolver), &mut |_: &Path| {
            Ok(part(SPACER_DOC))
        })
        .expect("regen");
        assert_eq!(report.successful_instances, 3, "{:?}", failures(&report));

        let default = leaf_volume(&report, "instance:default");
        let thick = leaf_volume(&report, "instance:thick");
        // The Mock kernel's volume is only a proxy; exact volumes are checked
        // with OCCT in the CLI tests. Here the overridden instance must differ.
        assert!(
            (thick - default).abs() > 1e-9,
            "default {default} m^3, thick {thick} m^3"
        );
        assert_eq!(
            report.scene.leaves[2]
                .library
                .as_ref()
                .expect("library")
                .parameter_overrides["thickness"],
            "1.2 cm"
        );

        let sources: Vec<_> = report
            .scene
            .leaves
            .iter()
            .map(|l| l.library.clone().expect("library leaf"))
            .collect();
        assert!(sources[0].parameter_overrides.is_empty());
        assert_eq!(sources[1].parameter_overrides["thickness"], "12 mm");
        assert_ne!(
            sources[0], sources[1],
            "different overrides, different source"
        );
    }

    #[test]
    fn invalid_overrides_fail_only_their_instance() {
        let (dir, table) = project();
        let resolver = LibraryResolver::new(dir.path(), table).expect("resolver");
        for (name, value, needle) in [
            ("thickness", "20 mm", "outside"),
            ("thickness", "8 deg", "Length unit"),
            ("hole_diameter", "9 mm", "does not allow"),
            ("width", "90 mm", "does not expose"),
            ("ghost", "1.5 mm", "no parameter with this name"),
        ] {
            let model = assembly(
                vec![library_component("component:spacer", "spacer", SPACER_DOC)],
                vec![
                    instance("component:spacer", "instance:ok", 0.0),
                    with_overrides(
                        instance("component:spacer", "instance:bad", 0.1),
                        &[(name, value)],
                    ),
                ],
            );
            let before = model.clone();
            let report = regen(dir.path(), &model, Some(&resolver), &mut |_: &Path| {
                Ok(part(SPACER_DOC))
            })
            .expect("regen");
            assert_eq!(report.successful_instances, 1, "{name}={value}");
            let message = &failures(&report)[0];
            assert!(
                message.contains(needle) && message.contains(name),
                "{name}={value}: {message}"
            );
            assert_eq!(model, before);
        }
    }

    #[test]
    fn non_literal_overrides_make_the_document_invalid() {
        let (dir, table) = project();
        let resolver = LibraryResolver::new(dir.path(), table).expect("resolver");
        for value in ["8", "width * 2", "inf mm", "NaN mm"] {
            let model = assembly(
                vec![library_component("component:spacer", "spacer", SPACER_DOC)],
                vec![with_overrides(
                    instance("component:spacer", "instance:bad", 0.0),
                    &[("thickness", value)],
                )],
            );
            let error = regen(dir.path(), &model, Some(&resolver), &mut |_: &Path| {
                Ok(part(SPACER_DOC))
            })
            .expect_err(value);
            assert!(error.to_string().contains("explicit"), "{value}: {error}");
        }
    }

    #[test]
    fn overrides_are_only_valid_on_library_part_instances() {
        let doc = DocumentId::new("doc:spacer_stack").expect("id");
        let path_component = Component::new(
            ComponentId::new("component:plate").expect("id"),
            "parts/plate.ocad.d",
            DocumentId::new("doc:plate").expect("id"),
        );
        let model = assembly(
            vec![path_component],
            vec![with_overrides(
                instance("component:plate", "instance:a", 0.0),
                &[("thickness", "8 mm")],
            )],
        );
        let error = model.validate(&doc).expect_err("path instance");
        assert!(error.to_string().contains("library part"), "{error}");

        let model = assembly(
            vec![library_component("component:spacer", "spacer", SPACER_DOC)],
            vec![with_overrides(
                instance("component:spacer", "instance:a", 0.0),
                &[("Bad Name", "8 mm")],
            )],
        );
        assert!(model.validate(&doc).is_err());

        // Serialized only when present, sorted by name.
        let plain =
            serde_json::to_string(&instance("component:spacer", "instance:a", 0.0)).expect("json");
        assert!(!plain.contains("parameter_overrides"));
        let json = serde_json::to_string(&with_overrides(
            instance("component:spacer", "instance:a", 0.0),
            &[("thickness", "8 mm"), ("hole_diameter", "8 mm")],
        ))
        .expect("json");
        assert!(
            json.contains(r#""parameter_overrides":{"hole_diameter":"8 mm","thickness":"8 mm"}"#)
        );
    }

    #[test]
    fn resolver_loads_the_table_from_the_explicit_project_root() {
        let (dir, table) = project();
        assert!(
            LibraryResolver::load(dir.path()).is_err(),
            "no table file yet"
        );
        write(
            &dir.path().join(LIBRARY_TABLE_FILE),
            &table.to_canonical_json().expect("json"),
        );
        let resolver = LibraryResolver::load(dir.path()).expect("resolver");
        let resolved = resolver
            .resolve_reference(&LibraryRef::parse("basic:spacer").expect("ref"))
            .expect("resolved");
        assert_eq!(resolved.document.as_str(), SPACER_DOC);
        assert_eq!(resolved.revision, table.libraries[0].revision);
    }
}
