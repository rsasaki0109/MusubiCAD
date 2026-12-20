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
//! Each entry's `checksums.json` must list exactly the files present in the
//! entry directory (other than itself), so no file can sit in an entry
//! unverified. Symbolic links, special files and nested `.ocad.d` documents
//! inside an entry are refused. Loading an entry document (MCAD-P18-004)
//! verifies the files against their checksums with the existing `.ocad`
//! reader. Together the two checks refuse both an edited checksum manifest
//! and an edited, added or removed document file.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use opencad_core::{sha256_hex, OpenCadError, Result};
use serde::Deserialize;

use crate::library::{
    validate_library_path, LibraryManifest, LibraryRevision, LibraryTable, LIBRARY_MANIFEST_FILE,
};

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
    /// Every file inside `<library_path>/<entry_path>`, as `/`-separated paths
    /// relative to the entry, excluding the top-level `checksums.json`.
    /// Implementations refuse entries holding links or nested documents.
    fn list_entry_files(&self, library_path: &str, entry_path: &str) -> Result<Vec<String>>;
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
        let file_ok = !file.chars().any(|c| c.is_whitespace() || c.is_control())
            && file != ENTRY_CHECKSUMS_FILE
            && validate_library_path(file).is_ok();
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
    validate_library_path(library_path)?;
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
        let on_disk: BTreeSet<String> = source
            .list_entry_files(library_path, &entry.path)?
            .into_iter()
            .collect();
        if let Some(file) = on_disk.iter().find(|f| !checksums.contains_key(*f)) {
            return Err(OpenCadError::validation(format!(
                "library entry '{}': file '{file}' is not listed in checksums.json, \
                 so it would not be verified",
                entry.entry
            )));
        }
        if let Some(file) = checksums.keys().find(|f| !on_disk.contains(*f)) {
            return Err(OpenCadError::validation(format!(
                "library entry '{}': checksums.json lists '{file}', which does not exist",
                entry.entry
            )));
        }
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
        validate_library_path(relative)?;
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

    /// Canonical directory of an expanded entry, contained in its library.
    pub(crate) fn entry_dir(&self, library_path: &str, entry_path: &str) -> Result<PathBuf> {
        let dir = self.library_dir(library_path)?;
        let entry = self.contained(&dir, entry_path, "library entry")?;
        if !entry.is_dir() {
            return Err(OpenCadError::validation(format!(
                "library entry '{entry_path}' must be an expanded .ocad.d directory; \
                 packed .ocad entries are not supported yet"
            )));
        }
        Ok(entry)
    }

    /// Hash every file of an entry and compare it with the entry's
    /// `checksums.json`, which must list exactly the files present.
    pub(crate) fn verify_entry_files(&self, library_path: &str, entry_path: &str) -> Result<()> {
        let entry = self.entry_dir(library_path, entry_path)?;
        let checksums = parse_entry_checksums(
            entry_path,
            &self.read_entry_checksums(library_path, entry_path)?,
        )?;
        let files = self.list_entry_files(library_path, entry_path)?;
        if files.len() != checksums.len() || files.iter().any(|f| !checksums.contains_key(f)) {
            return Err(OpenCadError::validation(format!(
                "library entry '{entry_path}': files do not match checksums.json"
            )));
        }
        for (file, expected) in &checksums {
            let bytes = fs::read(entry.join(file)).map_err(|err| {
                OpenCadError::not_found(format!(
                    "cannot read library entry file '{entry_path}/{file}': {err}"
                ))
            })?;
            // The same line-ending rule as document checksums: a Windows
            // checkout with CRLF JSON still matches the pinned entry.
            if opencad_core::document_file_sha256_hex(file, &bytes) != *expected {
                return Err(OpenCadError::validation(format!(
                    "library entry file '{entry_path}/{file}' does not match its checksum"
                )));
            }
        }
        Ok(())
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
        let entry = self.entry_dir(library_path, entry_path)?;
        let checksums = self.contained(&entry, ENTRY_CHECKSUMS_FILE, "entry checksums")?;
        Self::read_text(&checksums)
    }

    fn list_entry_files(&self, library_path: &str, entry_path: &str) -> Result<Vec<String>> {
        let entry = self.entry_dir(library_path, entry_path)?;
        let mut files = Vec::new();
        collect_entry_files(&entry, &entry, entry_path, &mut files)?;
        files.retain(|f| f != ENTRY_CHECKSUMS_FILE);
        files.sort();
        Ok(files)
    }
}

/// Walk `dir` (inside `root`) without following links, collecting regular
/// files as `/`-separated paths relative to `root`.
fn collect_entry_files(
    root: &Path,
    dir: &Path,
    entry_path: &str,
    out: &mut Vec<String>,
) -> Result<()> {
    let read = fs::read_dir(dir).map_err(|err| {
        OpenCadError::not_found(format!("cannot list '{}': {err}", dir.display()))
    })?;
    for item in read {
        let item = item.map_err(|err| {
            OpenCadError::not_found(format!("cannot list '{}': {err}", dir.display()))
        })?;
        let path = item.path();
        let relative = path
            .strip_prefix(root)
            .ok()
            .and_then(|p| {
                p.components()
                    .map(|c| c.as_os_str().to_str())
                    .collect::<Option<Vec<_>>>()
            })
            .map(|parts| parts.join("/"))
            .ok_or_else(|| {
                OpenCadError::validation(format!(
                    "library entry '{entry_path}' contains a file name that is not UTF-8: '{}'",
                    path.display()
                ))
            })?;
        let meta = fs::symlink_metadata(&path).map_err(|err| {
            OpenCadError::not_found(format!("cannot inspect '{}': {err}", path.display()))
        })?;
        let kind = meta.file_type();
        if kind.is_symlink() {
            return Err(OpenCadError::validation(format!(
                "library entry '{entry_path}' contains the symbolic link '{relative}'; \
                 links inside library entries are not allowed"
            )));
        } else if kind.is_dir() {
            if relative.ends_with(".ocad.d") {
                return Err(OpenCadError::validation(format!(
                    "library entry '{entry_path}' contains the nested document '{relative}'; \
                     nested documents inside library entries are not supported"
                )));
            }
            collect_entry_files(root, &path, entry_path, out)?;
        } else if kind.is_file() {
            out.push(relative);
        } else {
            return Err(OpenCadError::validation(format!(
                "library entry '{entry_path}' contains '{relative}', which is not a regular file"
            )));
        }
    }
    Ok(())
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
                ("libs/f/nuts/hex_nut.ocad.d/document.ocad.json", "{}"),
                ("libs/f/nuts/hex_nut.ocad.d/graph/features.json", "{}"),
                ("libs/f/washer.ocad.d/document.ocad.json", "{}"),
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
        fn list_entry_files(&self, library_path: &str, entry_path: &str) -> Result<Vec<String>> {
            let prefix = format!("{library_path}/{entry_path}/");
            Ok(self
                .files
                .keys()
                .filter_map(|k| k.strip_prefix(&prefix))
                .filter(|f| *f != ENTRY_CHECKSUMS_FILE)
                .map(str::to_string)
                .collect())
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
        for file in [
            "nuts/hex_nut.ocad.d/document.ocad.json",
            "nuts/hex_nut.ocad.d/graph/features.json",
            "washer.ocad.d/document.ocad.json",
        ] {
            write(&lib.join(file), "{}");
        }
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

    fn copy_dir(from: &Path, to: &Path) {
        fs::create_dir_all(to).expect("mkdir");
        for item in fs::read_dir(from).expect("read_dir") {
            let path = item.expect("item").path();
            let target = to.join(path.file_name().expect("name"));
            if path.is_dir() {
                copy_dir(&path, &target);
            } else {
                fs::copy(&path, &target).expect("copy");
            }
        }
    }

    #[test]
    fn checksums_must_list_exactly_the_entry_files() {
        let mut extra = MemorySource::new();
        extra
            .files
            .insert("libs/f/washer.ocad.d/graph/evil.json".into(), "{}".into());
        let message = compute_library_revision(&extra, "libs/f")
            .expect_err("unlisted")
            .to_string();
        assert!(
            message.contains("graph/evil.json") && message.contains("not listed"),
            "{message}"
        );

        let mut missing = MemorySource::new();
        missing
            .files
            .remove("libs/f/nuts/hex_nut.ocad.d/graph/features.json");
        let message = compute_library_revision(&missing, "libs/f")
            .expect_err("missing")
            .to_string();
        assert!(
            message.contains("graph/features.json") && message.contains("does not exist"),
            "{message}"
        );

        let dir = project();
        write(&dir.path().join("libs/f/washer.ocad.d/notes.txt"), "x");
        let source = FsLibrarySource::new(dir.path()).expect("source");
        let message = compute_library_revision(&source, "libs/f")
            .expect_err("unlisted on disk")
            .to_string();
        assert!(message.contains("notes.txt"), "{message}");
    }

    #[test]
    fn backslash_and_escaping_paths_are_refused_everywhere() {
        // Library path.
        assert!(compute_library_revision(&MemorySource::new(), "libs\\f").is_err());
        // Entry path in the manifest.
        let mut source = MemorySource::new();
        source.files.insert(
            "libs/f/library.ocad-lib.json".into(),
            MANIFEST.replace("nuts/hex_nut.ocad.d", "nuts\\\\hex_nut.ocad.d"),
        );
        assert!(compute_library_revision(&source, "libs/f").is_err());
        // Library path in the table.
        assert!(LibraryTable::from_json(&format!(
            r#"{{"schema":"{LIBRARY_TABLE_SCHEMA}","libraries":[{{"nickname":"f","path":"libs\\f","revision":"{GOLDEN}"}}]}}"#
        ))
        .and_then(|t| t.validate())
        .is_err());
        // Checksum keys.
        let hash = "1".repeat(64);
        for key in ["graph\\\\x.json", "../x.json", "/x.json", "checksums.json"] {
            let mut source = MemorySource::new();
            source.files.insert(
                "libs/f/washer.ocad.d/checksums.json".into(),
                format!(r#"{{"algorithm":"sha256","files":{{"{key}":"{hash}"}}}}"#),
            );
            let message = compute_library_revision(&source, "libs/f")
                .expect_err(key)
                .to_string();
            assert!(message.contains("malformed"), "{key}: {message}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn filesystem_entries_refuse_links_and_nested_documents() {
        let dir = project();
        let washer = dir.path().join("libs/f/washer.ocad.d");
        std::os::unix::fs::symlink(washer.join("document.ocad.json"), washer.join("alias.json"))
            .expect("symlink");
        let source = FsLibrarySource::new(dir.path()).expect("source");
        let message = source
            .list_entry_files("libs/f", "washer.ocad.d")
            .expect_err("link")
            .to_string();
        assert!(message.contains("symbolic link"), "{message}");

        let dir = project();
        write(
            &dir.path()
                .join("libs/f/washer.ocad.d/parts/child.ocad.d/document.ocad.json"),
            "{}",
        );
        let source = FsLibrarySource::new(dir.path()).expect("source");
        let message = source
            .list_entry_files("libs/f", "washer.ocad.d")
            .expect_err("nested")
            .to_string();
        assert!(message.contains("nested"), "{message}");
    }

    #[test]
    fn a_real_example_document_can_be_a_library_entry() {
        let dir = tempfile::tempdir().expect("tempdir");
        let lib = dir.path().join("libs/parts");
        let example =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/bearing_carrier.ocad.d");
        let target = lib.join("bearing_carrier.ocad.d");
        copy_dir(&example, &target);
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
