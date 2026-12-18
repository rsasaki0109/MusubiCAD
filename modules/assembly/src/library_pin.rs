//! Library content pins and the explicit library loader (ADR-113, MCAD-P18-003).
//!
//! A [`LibraryRevision`] pins a library's manifest and the checksum manifests
//! of all its entry documents. Resolution compares the pin in the project
//! table with the revision computed from the library actually on disk, and
//! refuses on mismatch. It never falls back to unpinned contents.
//!
//! All reads go through the [`LibrarySource`] trait. The only filesystem
//! implementation, [`FsLibrarySource`], is constructed by the caller with an
//! explicit project root. It never searches parent directories and never
//! touches the network.
//!
//! ## Pin format (`musubicad.library-pin/1`)
//!
//! The revision is `sha256:` plus the lowercase hex SHA-256 of this UTF-8 text:
//!
//! ```text
//! musubicad.library-pin/1\n
//! manifest <byte length>\n<canonical manifest JSON>
//! entry <entry name> <entry path>\n
//! <file path> <sha256 hex>\n        (one line per checksummed file, sorted by path)
//! ...                               (entries in canonical order, sorted by name)
//! ```
//!
//! The manifest JSON is [`LibraryManifest::to_canonical_json`]. Each entry's
//! `checksums.json` is parsed and re-emitted in this line form, so whitespace
//! and line-ending differences (for example a Windows checkout with CRLF) do
//! not change the pin, while any change to a recorded file checksum does.
//!
//! The pin covers the checksum manifests, not the document bytes directly.
//! Loading an entry document (MCAD-P18-004) verifies the files against their
//! checksums with the existing `.ocad` reader. Together the two checks refuse
//! both an edited checksum manifest and an edited document file.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use opencad_core::{sha256_hex, OpenCadError, Result};
use serde::Deserialize;

use crate::component::Component;
use crate::library::{LibraryManifest, LibraryRevision, LibraryTable, LIBRARY_MANIFEST_FILE};

/// Pin format tag; part of the hashed text.
pub const LIBRARY_PIN_FORMAT: &str = "musubicad.library-pin/1";
/// Checksum manifest file inside an expanded `.ocad.d` document.
pub const ENTRY_CHECKSUMS_FILE: &str = "checksums.json";

/// Explicit read access to libraries. Paths are the relative strings stored in
/// the library table (`library_path`) and in the manifest (`entry_path`);
/// implementations enforce containment.
pub trait LibrarySource {
    /// Raw bytes of `<library_path>/library.ocad-lib.json`.
    fn read_manifest(&self, library_path: &str) -> Result<String>;
    /// Raw bytes of `<library_path>/<entry_path>/checksums.json`.
    fn read_entry_checksums(&self, library_path: &str, entry_path: &str) -> Result<String>;
}

/// A library whose on-disk content matches its table pin.
#[derive(Debug, Clone, PartialEq)]
pub struct PinnedLibrary {
    pub nickname: String,
    pub path: String,
    pub manifest: LibraryManifest,
    pub revision: LibraryRevision,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EntryChecksums {
    algorithm: String,
    files: BTreeMap<String, String>,
}

fn parse_entry_checksums(entry: &str, text: &str) -> Result<BTreeMap<String, String>> {
    let parsed: EntryChecksums = serde_json::from_str(text).map_err(|e| {
        OpenCadError::validation(format!(
            "library entry '{entry}': invalid checksums.json: {e}"
        ))
    })?;
    if parsed.algorithm != "sha256" {
        return Err(OpenCadError::validation(format!(
            "library entry '{entry}': unsupported checksum algorithm '{}'",
            parsed.algorithm
        )));
    }
    if parsed.files.is_empty() {
        return Err(OpenCadError::validation(format!(
            "library entry '{entry}': checksums.json lists no files"
        )));
    }
    for (file, hash) in &parsed.files {
        let file_ok =
            !file.is_empty() && !file.chars().any(|c| c.is_whitespace() || c.is_control());
        let hash_ok =
            hash.len() == 64 && hash.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
        if !file_ok || !hash_ok {
            return Err(OpenCadError::validation(format!(
                "library entry '{entry}': malformed checksum line for '{file}'"
            )));
        }
    }
    Ok(parsed.files)
}

/// Load a library's manifest and compute its revision from `source`.
pub fn compute_library_revision(
    source: &dyn LibrarySource,
    library_path: &str,
) -> Result<(LibraryManifest, LibraryRevision)> {
    Component::validate_source_path(library_path)?;
    let manifest = LibraryManifest::from_json(&source.read_manifest(library_path)?)?;
    let canonical = manifest.to_canonical_json()?;
    let mut text = format!(
        "{LIBRARY_PIN_FORMAT}\nmanifest {}\n{canonical}",
        canonical.len()
    );
    let mut entries: Vec<_> = manifest.entries.iter().collect();
    entries.sort_by(|a, b| a.entry.cmp(&b.entry));
    for entry in entries {
        let checksums = parse_entry_checksums(
            &entry.entry,
            &source.read_entry_checksums(library_path, &entry.path)?,
        )?;
        text.push_str(&format!("entry {} {}\n", entry.entry, entry.path));
        for (file, hash) in checksums {
            text.push_str(&format!("{file} {hash}\n"));
        }
    }
    let revision = LibraryRevision::new(format!("sha256:{}", sha256_hex(text.as_bytes())))?;
    Ok((manifest, revision))
}

/// Resolve `nickname` through `table`, refusing unless the library on disk
/// matches the pinned revision.
pub fn resolve_pinned_library(
    source: &dyn LibrarySource,
    table: &LibraryTable,
    nickname: &str,
) -> Result<PinnedLibrary> {
    table.validate()?;
    let entry = table.library(nickname).ok_or_else(|| {
        OpenCadError::not_found(format!("library table has no library '{nickname}'"))
    })?;
    let (manifest, actual) = compute_library_revision(source, &entry.path)
        .map_err(|e| e.with_context(format!("library '{nickname}'")))?;
    if actual != entry.revision {
        return Err(OpenCadError::validation(format!(
            "library '{nickname}' at '{}' does not match its pin: table has {}, library is {}; \
             review the library change and re-pin it",
            entry.path,
            entry.revision.as_str(),
            actual.as_str()
        )));
    }
    Ok(PinnedLibrary {
        nickname: entry.nickname.clone(),
        path: entry.path.clone(),
        manifest,
        revision: actual,
    })
}

/// Filesystem library source rooted at an explicit, canonical project root.
#[derive(Debug, Clone)]
pub struct FsLibrarySource {
    root: PathBuf,
}

impl FsLibrarySource {
    /// `project_root` must exist. It is canonicalized once; every read must
    /// stay inside it after resolving symbolic links.
    pub fn new(project_root: &Path) -> Result<Self> {
        let root = fs::canonicalize(project_root).map_err(|err| {
            OpenCadError::not_found(format!(
                "project root '{}' is not accessible: {err}",
                project_root.display()
            ))
        })?;
        Ok(Self { root })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Canonical path of `relative` under `base`, refusing escapes.
    fn contained(&self, base: &Path, relative: &str, what: &str) -> Result<PathBuf> {
        Component::validate_source_path(relative)?;
        let joined = base.join(relative);
        let canonical = fs::canonicalize(&joined).map_err(|err| {
            OpenCadError::not_found(format!("{what} '{}' not found: {err}", joined.display()))
        })?;
        if !canonical.starts_with(base) {
            return Err(OpenCadError::validation(format!(
                "{what} '{relative}' resolves outside '{}'",
                base.display()
            )));
        }
        Ok(canonical)
    }

    fn library_dir(&self, library_path: &str) -> Result<PathBuf> {
        let dir = self.contained(&self.root, library_path, "library directory")?;
        if !dir.is_dir() {
            return Err(OpenCadError::validation(format!(
                "library '{library_path}' is not a directory"
            )));
        }
        Ok(dir)
    }

    fn read_text(path: &Path) -> Result<String> {
        fs::read_to_string(path).map_err(|err| {
            OpenCadError::not_found(format!("cannot read '{}': {err}", path.display()))
        })
    }
}

impl LibrarySource for FsLibrarySource {
    fn read_manifest(&self, library_path: &str) -> Result<String> {
        let dir = self.library_dir(library_path)?;
        let manifest = self.contained(&dir, LIBRARY_MANIFEST_FILE, "library manifest")?;
        Self::read_text(&manifest)
    }

    fn read_entry_checksums(&self, library_path: &str, entry_path: &str) -> Result<String> {
        let dir = self.library_dir(library_path)?;
        let entry = self.contained(&dir, entry_path, "library entry")?;
        if !entry.is_dir() {
            return Err(OpenCadError::validation(format!(
                "library entry '{entry_path}' must be an expanded .ocad.d directory; \
                 packed .ocad entries are not supported yet"
            )));
        }
        let checksums = self.contained(&entry, ENTRY_CHECKSUMS_FILE, "entry checksums")?;
        Self::read_text(&checksums)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::LIBRARY_TABLE_SCHEMA;
    use std::cell::RefCell;

    const MANIFEST: &str = r#"{"schema":"musubicad.library/1","name":"fasteners","entries":[
        {"entry":"washer","path":"washer.ocad.d","document":"doc:washer"},
        {"entry":"hex_nut","path":"nuts/hex_nut.ocad.d","document":"doc:hex_nut"}]}"#;
    const NUT_SUMS: &str = r#"{"algorithm":"sha256","files":{
        "graph/features.json":"1111111111111111111111111111111111111111111111111111111111111111",
        "document.ocad.json":"2222222222222222222222222222222222222222222222222222222222222222"}}"#;
    const WASHER_SUMS: &str = r#"{"algorithm":"sha256","files":{
        "document.ocad.json":"3333333333333333333333333333333333333333333333333333333333333333"}}"#;

    /// In-memory source; records reads so tests can check what was touched.
    struct MemorySource {
        files: BTreeMap<String, String>,
        reads: RefCell<Vec<String>>,
    }

    impl MemorySource {
        fn new() -> Self {
            let files = [
                ("libs/f/library.ocad-lib.json", MANIFEST),
                ("libs/f/nuts/hex_nut.ocad.d/checksums.json", NUT_SUMS),
                ("libs/f/washer.ocad.d/checksums.json", WASHER_SUMS),
            ]
            .into_iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
            Self {
                files,
                reads: RefCell::new(Vec::new()),
            }
        }
        fn get(&self, key: String) -> Result<String> {
            self.reads.borrow_mut().push(key.clone());
            self.files
                .get(&key)
                .cloned()
                .ok_or_else(|| OpenCadError::not_found(key))
        }
    }

    impl LibrarySource for MemorySource {
        fn read_manifest(&self, library_path: &str) -> Result<String> {
            self.get(format!("{library_path}/{LIBRARY_MANIFEST_FILE}"))
        }
        fn read_entry_checksums(&self, library_path: &str, entry_path: &str) -> Result<String> {
            self.get(format!(
                "{library_path}/{entry_path}/{ENTRY_CHECKSUMS_FILE}"
            ))
        }
    }

    /// Independently computed (Python hashlib over the documented text).
    const GOLDEN: &str = "sha256:9b0db89b49446b6249ec4d66efa1911941ed4e44fa6ecdc7f6b07fd526565a6b";

    fn table(revision: &str) -> LibraryTable {
        LibraryTable::from_json(&format!(
            r#"{{"schema":"{LIBRARY_TABLE_SCHEMA}","libraries":[{{"nickname":"fasteners","path":"libs/f","revision":"{revision}"}}]}}"#
        ))
        .expect("table")
    }

    #[test]
    fn revision_matches_the_documented_golden_pin() {
        let (manifest, revision) =
            compute_library_revision(&MemorySource::new(), "libs/f").expect("revision");
        assert_eq!(manifest.entries.len(), 2);
        assert_eq!(revision.as_str(), GOLDEN);
    }

    #[test]
    fn whitespace_and_order_do_not_change_the_pin_but_content_does() {
        let base = compute_library_revision(&MemorySource::new(), "libs/f")
            .expect("base")
            .1;

        let mut reformatted = MemorySource::new();
        let pretty: serde_json::Value = serde_json::from_str(NUT_SUMS).expect("json");
        reformatted.files.insert(
            "libs/f/nuts/hex_nut.ocad.d/checksums.json".into(),
            serde_json::to_string_pretty(&pretty)
                .expect("pretty")
                .replace('\n', "\r\n"),
        );
        let reordered: serde_json::Value = serde_json::from_str(MANIFEST).expect("json");
        let mut entries = reordered["entries"].as_array().expect("entries").clone();
        entries.reverse();
        let mut manifest = reordered.clone();
        manifest["entries"] = entries.into();
        reformatted
            .files
            .insert("libs/f/library.ocad-lib.json".into(), manifest.to_string());
        assert_eq!(
            compute_library_revision(&reformatted, "libs/f")
                .expect("rev")
                .1,
            base
        );

        let mut edited = MemorySource::new();
        edited.files.insert(
            "libs/f/washer.ocad.d/checksums.json".into(),
            WASHER_SUMS.replace("3333", "3334"),
        );
        assert_ne!(
            compute_library_revision(&edited, "libs/f").expect("rev").1,
            base
        );

        let mut described = MemorySource::new();
        described.files.insert(
            "libs/f/library.ocad-lib.json".into(),
            MANIFEST.replace(
                r#""name":"fasteners","#,
                r#""name":"fasteners","description":"x","#,
            ),
        );
        assert_ne!(
            compute_library_revision(&described, "libs/f")
                .expect("rev")
                .1,
            base
        );
    }

    #[test]
    fn resolution_accepts_the_pin_and_names_both_revisions_on_mismatch() {
        let source = MemorySource::new();
        let pinned = resolve_pinned_library(&source, &table(GOLDEN), "fasteners").expect("pinned");
        assert_eq!(pinned.revision.as_str(), GOLDEN);
        assert_eq!(pinned.path, "libs/f");

        let stale = format!("sha256:{}", "0".repeat(64));
        let message = resolve_pinned_library(&source, &table(&stale), "fasteners")
            .expect_err("stale pin")
            .to_string();
        assert!(
            message.contains(&stale) && message.contains(GOLDEN),
            "{message}"
        );

        let missing = resolve_pinned_library(&source, &table(GOLDEN), "motors").expect_err("none");
        assert!(missing.to_string().contains("motors"));
    }

    #[test]
    fn malformed_checksum_manifests_are_refused() {
        for (bad, needle) in [
            (r#"{"algorithm":"md5","files":{"a":"1"}}"#, "algorithm"),
            (r#"{"algorithm":"sha256","files":{}}"#, "no files"),
            (
                r#"{"algorithm":"sha256","files":{"a b":"1111111111111111111111111111111111111111111111111111111111111111"}}"#,
                "malformed",
            ),
            (r#"{"algorithm":"sha256","files":{"a":"ABC"}}"#, "malformed"),
            (
                r#"{"algorithm":"sha256","files":{"a":"1"},"extra":1}"#,
                "unknown field",
            ),
        ] {
            let mut source = MemorySource::new();
            source
                .files
                .insert("libs/f/washer.ocad.d/checksums.json".into(), bad.into());
            let message = compute_library_revision(&source, "libs/f")
                .expect_err("refuse")
                .to_string();
            assert!(message.contains(needle), "{needle}: {message}");
        }
        assert!(compute_library_revision(&MemorySource::new(), "../libs").is_err());
    }

    // ---- filesystem source ----

    fn write(path: &Path, text: &str) {
        fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        fs::write(path, text).expect("write");
    }

    fn project() -> tempfile::TempDir {
        let dir = tempfile::tempdir().expect("tempdir");
        let lib = dir.path().join("libs/f");
        write(&lib.join(LIBRARY_MANIFEST_FILE), MANIFEST);
        write(
            &lib.join("nuts/hex_nut.ocad.d").join(ENTRY_CHECKSUMS_FILE),
            NUT_SUMS,
        );
        write(
            &lib.join("washer.ocad.d").join(ENTRY_CHECKSUMS_FILE),
            WASHER_SUMS,
        );
        dir
    }

    #[test]
    fn filesystem_source_matches_memory_source_and_detects_tampering() {
        let dir = project();
        let source = FsLibrarySource::new(dir.path()).expect("source");
        let pinned = resolve_pinned_library(&source, &table(GOLDEN), "fasteners").expect("pinned");
        assert_eq!(pinned.revision.as_str(), GOLDEN);

        write(
            &dir.path()
                .join("libs/f/washer.ocad.d")
                .join(ENTRY_CHECKSUMS_FILE),
            &WASHER_SUMS.replace("3333", "4444"),
        );
        assert!(resolve_pinned_library(&source, &table(GOLDEN), "fasteners").is_err());
    }

    #[test]
    fn filesystem_source_refuses_missing_packed_and_escaping_paths() {
        let dir = project();
        let source = FsLibrarySource::new(dir.path()).expect("source");
        assert!(source.read_manifest("libs/missing").is_err());
        assert!(source.read_manifest("../outside").is_err());
        assert!(source
            .read_entry_checksums("libs/f", "../f/washer.ocad.d")
            .is_err());

        write(&dir.path().join("libs/f/packed.ocad"), "zip");
        let packed = source
            .read_entry_checksums("libs/f", "packed.ocad")
            .expect_err("packed");
        assert!(packed.to_string().contains("packed"), "{packed}");

        assert!(FsLibrarySource::new(&dir.path().join("nope")).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn filesystem_source_refuses_symlink_escapes() {
        let outside = project();
        let dir = tempfile::tempdir().expect("tempdir");
        fs::create_dir_all(dir.path().join("libs")).expect("mkdir");
        std::os::unix::fs::symlink(outside.path().join("libs/f"), dir.path().join("libs/f"))
            .expect("symlink");
        let source = FsLibrarySource::new(dir.path()).expect("source");
        let message = source
            .read_manifest("libs/f")
            .expect_err("escape")
            .to_string();
        assert!(message.contains("outside"), "{message}");

        // An entry symlinked out of its own library is refused too.
        let inside = project();
        std::os::unix::fs::symlink(
            outside.path().join("libs/f/washer.ocad.d"),
            inside.path().join("libs/f/linked.ocad.d"),
        )
        .expect("symlink");
        let source = FsLibrarySource::new(inside.path()).expect("source");
        let message = source
            .read_entry_checksums("libs/f", "linked.ocad.d")
            .expect_err("escape")
            .to_string();
        assert!(message.contains("outside"), "{message}");
    }

    #[test]
    fn a_real_example_document_can_be_a_library_entry() {
        let dir = tempfile::tempdir().expect("tempdir");
        let lib = dir.path().join("libs/parts");
        let example =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/bearing_carrier.ocad.d");
        let target = lib.join("bearing_carrier.ocad.d");
        fs::create_dir_all(&target).expect("mkdir");
        write(
            &target.join(ENTRY_CHECKSUMS_FILE),
            &fs::read_to_string(example.join(ENTRY_CHECKSUMS_FILE)).expect("example checksums"),
        );
        write(
            &lib.join(LIBRARY_MANIFEST_FILE),
            r#"{"schema":"musubicad.library/1","name":"parts","entries":[
                {"entry":"bearing_carrier","path":"bearing_carrier.ocad.d","document":"doc:bearing_carrier"}]}"#,
        );
        let source = FsLibrarySource::new(dir.path()).expect("source");
        let (_, first) = compute_library_revision(&source, "libs/parts").expect("revision");
        let (_, second) = compute_library_revision(&source, "libs/parts").expect("revision");
        assert_eq!(first, second, "pins are deterministic");
    }
}
