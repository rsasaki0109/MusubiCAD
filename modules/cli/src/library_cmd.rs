//! `musubicad lib`: list, show, search, verify and pin the part libraries of
//! one project (ADR-113, MCAD-P18-008).
//!
//! Every operation takes an explicit project root that holds
//! `musubicad-lib-table.json`; nothing searches parent directories and nothing
//! goes over the network. `list`, `show`, `search` and `verify` are
//! read-only. `pin` writes only the project table, never a `.ocad` document
//! or a library file.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;

use opencad_assembly::library::LIBRARY_TABLE_FILE;
use opencad_assembly::{
    compute_library_revision, ExposedParameter, FsLibrarySource, LibraryEntry, LibraryManifest,
    LibraryRef, LibraryResolver, LibraryRevision, LibraryTable,
};
use opencad_core::{DocumentKind, OpenCadError, Result};
use opencad_file::read_ocad;
use serde::Serialize;

/// Smallest regenerated volume accepted as a real solid (1 mm³).
const MIN_VERIFIED_VOLUME_M3: f64 = 1e-9;

/// `lib list`: every library in the table with its pin status.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LibraryListing {
    pub libraries: Vec<LibrarySummary>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LibrarySummary {
    pub nickname: String,
    pub path: String,
    /// The revision pinned in the project table.
    pub revision: LibraryRevision,
    /// The revision computed from the files now on disk.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current_revision: Option<LibraryRevision>,
    /// `true` only when the files on disk match the pin.
    pub pin_ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Entry names, sorted.
    pub entries: Vec<String>,
    /// Why the library could not be read, if it could not.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// `lib show nickname:entry`: one entry's public interface.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LibraryEntryDetail {
    pub reference: String,
    pub revision: LibraryRevision,
    pub pin_ok: bool,
    pub library_name: String,
    pub entry: LibraryEntry,
}

/// `lib search <text>`: entries whose names, tags or descriptions match.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LibrarySearch {
    pub query: String,
    pub matches: Vec<LibrarySearchHit>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LibrarySearchHit {
    pub reference: String,
    pub description: String,
    pub tags: Vec<String>,
    /// Names of the parameters an instance may override.
    pub exposed_parameters: Vec<String>,
    pub pin_ok: bool,
}

/// `lib verify`: pin, file and regeneration evidence for every entry.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LibraryVerification {
    pub passed: bool,
    pub libraries: Vec<LibraryVerificationResult>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LibraryVerificationResult {
    pub nickname: String,
    pub revision: LibraryRevision,
    pub pin_ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub entries: Vec<EntryVerification>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct EntryVerification {
    pub entry: String,
    pub passed: bool,
    /// Defaults first, then each boundary or allowed value of each exposed
    /// parameter in name order. Empty when the entry could not be resolved.
    pub cases: Vec<VerificationCase>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct VerificationCase {
    /// Empty for the library defaults.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub parameter_overrides: BTreeMap<String, String>,
    pub passed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub volume_m3: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// `lib pin <nickname>`: the table's previous and new revision.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LibraryPin {
    pub nickname: String,
    pub path: String,
    pub previous: LibraryRevision,
    pub revision: LibraryRevision,
    /// `false` when the pin already matched; the table is then not written.
    pub changed: bool,
}

fn load_table(project_root: &Path) -> Result<LibraryTable> {
    let path = project_root.join(LIBRARY_TABLE_FILE);
    let text = std::fs::read_to_string(&path).map_err(|err| {
        OpenCadError::not_found(format!(
            "library table '{}' is not readable: {err}",
            path.display()
        ))
    })?;
    LibraryTable::from_json(&text)
}

/// The manifest of one table library and its current revision.
fn read_library(
    source: &FsLibrarySource,
    path: &str,
) -> Result<(LibraryManifest, LibraryRevision)> {
    compute_library_revision(source, path)
}

pub fn list_libraries(project_root: &Path) -> Result<LibraryListing> {
    let table = load_table(project_root)?;
    let source = FsLibrarySource::new(project_root)?;
    let mut libraries = Vec::new();
    for library in &table.libraries {
        let mut summary = LibrarySummary {
            nickname: library.nickname.clone(),
            path: library.path.clone(),
            revision: library.revision.clone(),
            current_revision: None,
            pin_ok: false,
            name: None,
            description: None,
            entries: Vec::new(),
            error: None,
        };
        match read_library(&source, &library.path) {
            Ok((manifest, revision)) => {
                summary.pin_ok = revision == library.revision;
                summary.current_revision = Some(revision);
                summary.name = Some(manifest.name);
                summary.description = Some(manifest.description);
                summary.entries = manifest.entries.into_iter().map(|e| e.entry).collect();
                summary.entries.sort();
            }
            Err(err) => summary.error = Some(err.to_string()),
        }
        libraries.push(summary);
    }
    libraries.sort_by(|a, b| a.nickname.cmp(&b.nickname));
    Ok(LibraryListing { libraries })
}

pub fn show_entry(project_root: &Path, reference: &str) -> Result<LibraryEntryDetail> {
    let reference = LibraryRef::parse(reference)?;
    let table = load_table(project_root)?;
    let library = table.library(&reference.nickname).ok_or_else(|| {
        OpenCadError::not_found(format!(
            "library table has no library '{}'",
            reference.nickname
        ))
    })?;
    let source = FsLibrarySource::new(project_root)?;
    let (manifest, revision) = read_library(&source, &library.path)?;
    let entry = manifest.entry(&reference.entry).cloned().ok_or_else(|| {
        OpenCadError::not_found(format!(
            "library '{}' has no entry '{}'",
            reference.nickname, reference.entry
        ))
    })?;
    Ok(LibraryEntryDetail {
        reference: reference.to_string(),
        pin_ok: revision == library.revision,
        revision: library.revision.clone(),
        library_name: manifest.name,
        entry,
    })
}

pub fn search_libraries(project_root: &Path, query: &str) -> Result<LibrarySearch> {
    let needle = query.trim().to_lowercase();
    if needle.is_empty() {
        return Err(OpenCadError::validation("library search text is empty"));
    }
    let table = load_table(project_root)?;
    let source = FsLibrarySource::new(project_root)?;
    let mut matches = Vec::new();
    for library in &table.libraries {
        let (manifest, revision) = read_library(&source, &library.path).map_err(|err| {
            err.with_context(format!(
                "library '{}' (run `musubicad lib list` for details)",
                library.nickname
            ))
        })?;
        for entry in &manifest.entries {
            let reference = format!("{}:{}", library.nickname, entry.entry);
            let haystack = [
                reference.as_str(),
                manifest.name.as_str(),
                manifest.description.as_str(),
                entry.description.as_str(),
            ]
            .into_iter()
            .chain(entry.tags.iter().map(String::as_str));
            if haystack
                .into_iter()
                .any(|text| text.to_lowercase().contains(&needle))
            {
                matches.push(LibrarySearchHit {
                    reference,
                    description: entry.description.clone(),
                    tags: entry.tags.clone(),
                    exposed_parameters: entry
                        .exposed_parameters
                        .iter()
                        .map(|p| p.name.clone())
                        .collect(),
                    pin_ok: revision == library.revision,
                });
            }
        }
    }
    matches.sort_by(|a, b| a.reference.cmp(&b.reference));
    Ok(LibrarySearch {
        query: query.trim().to_string(),
        matches,
    })
}

/// The override sets `verify` regenerates: defaults, then each allowed
/// value, or else each range bound, of every exposed parameter.
fn verification_cases(exposed: &[ExposedParameter]) -> Vec<BTreeMap<String, String>> {
    let mut parameters: Vec<_> = exposed.iter().collect();
    parameters.sort_by(|a, b| a.name.cmp(&b.name));
    let mut cases = vec![BTreeMap::new()];
    for parameter in parameters {
        let values: Vec<&String> = if parameter.allowed.is_empty() {
            parameter.min.iter().chain(parameter.max.iter()).collect()
        } else {
            parameter.allowed.iter().collect()
        };
        for value in values {
            let case = BTreeMap::from([(parameter.name.clone(), value.clone())]);
            if !cases.contains(&case) {
                cases.push(case);
            }
        }
    }
    cases
}

/// Regenerate one entry with `overrides` and return its volume.
fn regenerate_case(
    entry: &opencad_assembly::ResolvedLibraryEntry,
    document: &opencad_file::OcadDocument,
    overrides: &BTreeMap<String, String>,
) -> Result<f64> {
    let mut parameters = document.parameters.clone();
    entry.apply_parameter_overrides(overrides, &mut parameters)?;
    let mut model = document.clone().into_part_model();
    let summary = crate::regen::regenerate_part(
        &mut model,
        Some(&parameters),
        Some(&document.semantic_refs),
    )?;
    match summary.volume_m3 {
        Some(volume) if volume >= MIN_VERIFIED_VOLUME_M3 => Ok(volume),
        Some(volume) => Err(OpenCadError::validation(format!(
            "regenerated volume {volume:e} m^3 is below {MIN_VERIFIED_VOLUME_M3:e} m^3"
        ))),
        None => Err(OpenCadError::validation(
            "regeneration produced no measurable solid",
        )),
    }
}

fn verify_entry(resolver: &LibraryResolver, reference: &LibraryRef) -> EntryVerification {
    let mut result = EntryVerification {
        entry: reference.entry.clone(),
        passed: false,
        cases: Vec::new(),
        error: None,
    };
    let resolved = match resolver.resolve_reference(reference) {
        Ok(resolved) => resolved,
        Err(err) => {
            result.error = Some(err.to_string());
            return result;
        }
    };
    let document = match read_ocad(&resolved.path) {
        Ok(document) => document,
        Err(err) => {
            result.error = Some(err.to_string());
            return result;
        }
    };
    if document.metadata.id != resolved.document
        || document.metadata.kind != DocumentKind::Part
        || document.assembly.is_some()
    {
        result.error = Some(format!(
            "entry document must be part '{}', found {:?} '{}'",
            resolved.document, document.metadata.kind, document.metadata.id
        ));
        return result;
    }
    for overrides in verification_cases(&resolved.exposed_parameters) {
        let outcome = regenerate_case(&resolved, &document, &overrides);
        result.cases.push(VerificationCase {
            passed: outcome.is_ok(),
            volume_m3: outcome.as_ref().ok().copied(),
            error: outcome.err().map(|err| err.to_string()),
            parameter_overrides: overrides,
        });
    }
    result.passed = result.cases.iter().all(|case| case.passed);
    result
}

/// Check each pin, hash each entry and regenerate each entry at its defaults
/// and at the boundary or allowed values of every exposed parameter.
/// `nickname` limits the check to one library.
pub fn verify_libraries(
    project_root: &Path,
    nickname: Option<&str>,
) -> Result<LibraryVerification> {
    let table = load_table(project_root)?;
    if let Some(nickname) = nickname {
        if table.library(nickname).is_none() {
            return Err(OpenCadError::not_found(format!(
                "library table has no library '{nickname}'"
            )));
        }
    }
    let source = FsLibrarySource::new(project_root)?;
    let resolver = LibraryResolver::new(project_root, table.clone())?;
    let mut libraries = Vec::new();
    let mut selected: Vec<_> = table
        .libraries
        .iter()
        .filter(|l| match nickname {
            Some(n) => l.nickname == n,
            None => true,
        })
        .collect();
    selected.sort_by(|a, b| a.nickname.cmp(&b.nickname));
    for library in selected {
        let mut result = LibraryVerificationResult {
            nickname: library.nickname.clone(),
            revision: library.revision.clone(),
            pin_ok: false,
            error: None,
            entries: Vec::new(),
        };
        match read_library(&source, &library.path) {
            Ok((manifest, revision)) if revision == library.revision => {
                result.pin_ok = true;
                let mut names: Vec<_> = manifest.entries.iter().map(|e| e.entry.clone()).collect();
                names.sort();
                for entry in names {
                    let reference = LibraryRef {
                        nickname: library.nickname.clone(),
                        entry,
                    };
                    result.entries.push(verify_entry(&resolver, &reference));
                }
            }
            Ok((_, revision)) => {
                result.error = Some(format!(
                    "library files are at {} but the table pins {}; review the change, \
                     then run `musubicad lib pin {}`",
                    revision.as_str(),
                    library.revision.as_str(),
                    library.nickname
                ));
            }
            Err(err) => result.error = Some(err.to_string()),
        }
        libraries.push(result);
    }
    let passed = libraries.iter().all(|library| {
        library.pin_ok && library.error.is_none() && library.entries.iter().all(|e| e.passed)
    });
    Ok(LibraryVerification { passed, libraries })
}

/// Re-pin `nickname` to the revision of its files on disk. Every entry's
/// files must match their checksums first, so a pin never records a library
/// that cannot be resolved. Only the project table is written, atomically.
pub fn pin_library(project_root: &Path, nickname: &str) -> Result<LibraryPin> {
    let mut table = load_table(project_root)?;
    let index = table
        .libraries
        .iter()
        .position(|l| l.nickname == nickname)
        .ok_or_else(|| {
            OpenCadError::not_found(format!("library table has no library '{nickname}'"))
        })?;
    let source = FsLibrarySource::new(project_root)?;
    let (manifest, revision) = read_library(&source, &table.libraries[index].path)?;
    let previous = table.libraries[index].revision.clone();
    table.libraries[index].revision = revision.clone();
    let resolver = LibraryResolver::new(project_root, table.clone())?;
    for entry in &manifest.entries {
        let reference = LibraryRef {
            nickname: nickname.to_string(),
            entry: entry.entry.clone(),
        };
        resolver
            .resolve_reference(&reference)
            .map_err(|err| err.with_context(format!("cannot pin library '{nickname}'")))?;
    }
    let changed = previous != revision;
    if changed {
        let text = table.to_canonical_json()?;
        let mut temp = tempfile::NamedTempFile::new_in(project_root).map_err(io_error)?;
        temp.write_all(text.as_bytes()).map_err(io_error)?;
        temp.as_file().sync_all().map_err(io_error)?;
        temp.persist(project_root.join(LIBRARY_TABLE_FILE))
            .map_err(|e| io_error(e.error))?;
    }
    Ok(LibraryPin {
        nickname: nickname.to_string(),
        path: table.libraries[index].path.clone(),
        previous,
        revision,
        changed,
    })
}

fn io_error(e: std::io::Error) -> OpenCadError {
    OpenCadError::Other(e.to_string())
}

const USAGE: &str = "usage: musubicad lib <list | show <nickname:entry> | search <text> | \
verify [nickname] | pin <nickname>> [--project-root DIR]";

/// `musubicad lib ...`; the project root defaults to the current directory.
pub fn cmd_lib(args: Vec<String>) -> Result<()> {
    let mut project_root = String::from(".");
    let mut positional = Vec::new();
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        if arg == "--project-root" {
            project_root = args.next().ok_or_else(|| OpenCadError::validation(USAGE))?;
        } else {
            positional.push(arg);
        }
    }
    let root = Path::new(&project_root);
    let print = |value: serde_json::Value| -> Result<()> {
        println!("{}", serde_json::to_string_pretty(&value)?);
        Ok(())
    };
    match positional
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        ["list"] => print(serde_json::to_value(list_libraries(root)?)?),
        ["show", reference] => print(serde_json::to_value(show_entry(root, reference)?)?),
        ["search", words @ ..] if !words.is_empty() => print(serde_json::to_value(
            search_libraries(root, &words.join(" "))?,
        )?),
        ["verify"] | ["verify", _] => {
            let report = verify_libraries(root, positional.get(1).map(String::as_str))?;
            print(serde_json::to_value(&report)?)?;
            if report.passed {
                Ok(())
            } else {
                Err(OpenCadError::validation("library verification failed"))
            }
        }
        ["pin", nickname] => print(serde_json::to_value(pin_library(root, nickname)?)?),
        _ => Err(OpenCadError::validation(USAGE)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use opencad_assembly::ExposedUnitKind;

    fn exposed(
        name: &str,
        allowed: &[&str],
        min: Option<&str>,
        max: Option<&str>,
    ) -> ExposedParameter {
        ExposedParameter {
            name: name.into(),
            unit: ExposedUnitKind::Length,
            allowed: allowed.iter().map(|s| s.to_string()).collect(),
            min: min.map(str::to_string),
            max: max.map(str::to_string),
        }
    }

    #[test]
    fn cases_cover_defaults_allowed_values_and_range_bounds_in_name_order() {
        let cases = verification_cases(&[
            exposed("thickness", &[], Some("4 mm"), Some("12 mm")),
            exposed("hole_diameter", &["8 mm", "10 mm"], None, None),
            exposed("free", &[], None, None),
        ]);
        let pairs: Vec<Vec<(&str, &str)>> = cases
            .iter()
            .map(|c| c.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect())
            .collect();
        assert_eq!(
            pairs,
            vec![
                vec![],
                vec![("hole_diameter", "8 mm")],
                vec![("hole_diameter", "10 mm")],
                vec![("thickness", "4 mm")],
                vec![("thickness", "12 mm")],
            ]
        );
    }

    #[test]
    fn missing_table_and_bad_arguments_are_refused() {
        let dir = tempfile::tempdir().expect("tempdir");
        assert!(list_libraries(dir.path())
            .expect_err("no table")
            .to_string()
            .contains(LIBRARY_TABLE_FILE));
        assert!(cmd_lib(vec!["frobnicate".into()]).is_err());
        assert!(cmd_lib(vec!["show".into()]).is_err());
        assert!(cmd_lib(vec!["list".into(), "--project-root".into()]).is_err());
        assert!(search_libraries(dir.path(), "  ").is_err());
    }
}
