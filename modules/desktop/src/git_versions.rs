//! Versions of a document that are saved in Git (ADR-152). Read-only.

use opencad_core::{OpenCadError, Result};
use opencad_file::expanded_dir::parse_document_files;
use opencad_file::{read_ocad_zip_bytes, OcadDocument};
use serde::Serialize;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Most versions listed, newest first.
pub const MAX_VERSIONS: usize = 50;

/// A commit that changed the document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DocumentVersion {
    /// Full commit ID.
    pub revision: String,
    pub short: String,
    /// Commit time, ISO 8601 with its UTC offset.
    pub committed_at: String,
    pub subject: String,
}

/// Saved versions of one document, newest first.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct DocumentVersions {
    pub versions: Vec<DocumentVersion>,
    /// Why there are none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unavailable: Option<String>,
}

/// The repository of a document, and its path inside.
struct Tracked {
    root: PathBuf,
    /// Relative to `root`, with `/` separators.
    document: String,
}

fn tracked(path: &str) -> Result<Tracked> {
    let full = Path::new(path);
    let Some(name) = full.file_name().and_then(|name| name.to_str()) else {
        return Err(OpenCadError::validation(format!(
            "'{path}' does not name a document"
        )));
    };
    let folder = match full.parent() {
        Some(folder) if !folder.as_os_str().is_empty() => folder,
        _ => Path::new("."),
    };
    // The prefix may hold spaces at either end, so only the line end goes.
    let root = git(folder, &["rev-parse", "--show-toplevel"])?;
    let root = PathBuf::from(String::from_utf8_lossy(&root).trim_end_matches(['\n', '\r']));
    let prefix = git(folder, &["rev-parse", "--show-prefix"])?;
    let prefix = String::from_utf8_lossy(&prefix);
    let prefix = prefix.trim_end_matches(['\n', '\r']);
    Ok(Tracked {
        root,
        document: format!("{prefix}{name}"),
    })
}

/// Commits that changed the document at `path`. A document outside a repository,
/// or never committed, has none, with the reason in `unavailable`.
pub fn list_document_versions(path: &str) -> Result<DocumentVersions> {
    let none = |reason: &str| {
        Ok(DocumentVersions {
            versions: Vec::new(),
            unavailable: Some(reason.into()),
        })
    };
    let Ok(place) = tracked(path) else {
        return none("This document is not in a Git repository, or Git is not installed.");
    };
    if git_line(&place.root, &["rev-parse", "-q", "--verify", "HEAD"]).is_err() {
        return none("Nothing is committed in this Git repository yet.");
    }
    let limit = format!("-n{MAX_VERSIONS}");
    let log = git(
        &place.root,
        &[
            "--literal-pathspecs",
            "log",
            "--no-show-signature",
            "--no-color",
            "-z",
            &limit,
            "--format=%H%x1f%h%x1f%cI%x1f%s",
            "--",
            &place.document,
        ],
    )?;
    let versions: Vec<_> = String::from_utf8_lossy(&log)
        .split('\0')
        .filter_map(|entry| {
            let mut fields = entry.trim_start_matches('\n').splitn(4, '\u{1f}');
            Some(DocumentVersion {
                revision: fields.next().filter(|id| !id.is_empty())?.into(),
                short: fields.next()?.into(),
                committed_at: fields.next()?.into(),
                subject: fields.next()?.into(),
            })
        })
        .collect();
    if versions.is_empty() {
        return none("This document is not committed to Git yet.");
    }
    Ok(DocumentVersions {
        versions,
        unavailable: None,
    })
}

/// The document at `path` as it was in the commit `revision`. The working files
/// are not touched.
pub fn document_at_version(path: &str, revision: &str) -> Result<OcadDocument> {
    // Only a commit ID, so nothing else reaches the git command line.
    if !(7..=64).contains(&revision.len()) || !revision.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(OpenCadError::validation(
            "a version is given by its commit ID",
        ));
    }
    let place = tracked(path)?;
    let commit = format!("{revision}^{{commit}}");
    let commit = git_line(&place.root, &["rev-parse", "-q", "--verify", &commit])
        .map_err(|_| OpenCadError::not_found(format!("commit {revision}")))?;
    let missing = || {
        OpenCadError::not_found(format!(
            "'{}' in commit {}",
            place.document,
            &commit[..commit.len().min(7)]
        ))
    };
    if !Path::new(path).is_dir() {
        let blob = format!("{commit}:{}", place.document);
        let bytes = git(&place.root, &["cat-file", "blob", &blob]).map_err(|_| missing())?;
        return read_ocad_zip_bytes(&bytes);
    }
    let files = document_files_at(&place.root, &commit, &place.document)?;
    if files.is_empty() {
        return Err(missing());
    }
    parse_document_files(&files)
}

/// Run git in `repo` and return what it prints.
pub fn git(repo: &Path, args: &[&str]) -> Result<Vec<u8>> {
    let mut command = Command::new("git");
    // The desktop app must not open a console window for each call.
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut command, 0x0800_0000);
    let output = command
        .current_dir(repo)
        .args(args)
        .output()
        .map_err(|error| OpenCadError::Other(format!("failed to run git: {error}")))?;
    if !output.status.success() {
        return Err(OpenCadError::Other(format!(
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    Ok(output.stdout)
}

/// As [`git`], for a short answer without surrounding white space.
pub fn git_line(repo: &Path, args: &[&str]) -> Result<String> {
    Ok(String::from_utf8_lossy(&git(repo, args)?)
        .trim()
        .to_string())
}

/// Read every file of `document` at `revision` into a map keyed by the path
/// inside the document.
pub fn document_files_at(
    repo: &Path,
    revision: &str,
    document: &str,
) -> Result<BTreeMap<String, Vec<u8>>> {
    let listing = git(
        repo,
        &[
            "ls-tree",
            "-r",
            "-z",
            "--name-only",
            revision,
            "--",
            document,
        ],
    )?;
    let prefix = format!("{document}/");
    let mut files = BTreeMap::new();
    for path in listing
        .split(|byte| *byte == 0)
        .filter(|path| !path.is_empty())
    {
        let path = String::from_utf8_lossy(path).to_string();
        let Some(relative) = path.strip_prefix(&prefix) else {
            continue;
        };
        let bytes = git(repo, &["show", &format!("{revision}:{path}")])?;
        files.insert(relative.to_string(), bytes);
    }
    Ok(files)
}
