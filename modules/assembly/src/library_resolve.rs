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

use crate::component::{Component, ComponentSourceKind};
use crate::library::{LibraryRef, LibraryRevision, LibraryTable, LIBRARY_TABLE_FILE};
use crate::library_pin::{resolve_pinned_library, FsLibrarySource, PinnedLibrary};

/// Where a regenerated leaf came from when its component is a library part.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LibraryLeafSource {
    pub reference: LibraryRef,
    pub revision: LibraryRevision,
}

/// A library entry resolved to a verified document directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedLibraryEntry {
    pub reference: LibraryRef,
    pub revision: LibraryRevision,
    pub document: DocumentId,
    /// Canonical path of the expanded entry directory.
    pub path: PathBuf,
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
    use opencad_feature::{bracket_base_plate, FeatureRegistry};
    use opencad_geometry::{MockGeometryKernel, RigidTransform};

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
                {{"entry":"spacer","path":"spacer.ocad.d","document":"{SPACER_DOC}"}}]}}"#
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
            parameters: opencad_graph::ParamGraph::new(),
            part: bracket_base_plate().expect("model"),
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
