//! Create an empty document at a new path (MCAD-P15-018).
//!
//! The desktop app, Agent API and MCP share this one writer. It never
//! overwrites: the target is reserved by the file system before writing.

use std::fs;
use std::path::Path;

use opencad_core::{DocumentId, DocumentKind, DocumentMetadata, OpenCadError, Result};
use opencad_file::{write_ocad, OcadDocument};
use serde::{Deserialize, Serialize};

/// Extension of an expanded document directory.
const EXPANDED_SUFFIX: &str = ".ocad.d";

/// Request shared by `opencad.new_document` and MCP `new_document`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewDocument {
    /// New `.ocad.d` directory or `.ocad` file. It must not exist.
    pub path: String,
    pub kind: DocumentKind,
    /// Stable ID such as `doc:flange`; derived from `name` when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub document_id: Option<String>,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CreatedDocument {
    /// The path written, including any extension that was added.
    pub created: String,
    pub document_id: String,
    pub name: String,
}

/// Document ID for a name: lower-case ASCII letters and digits joined by `_`.
/// Other letters cannot appear in an ID, so such names also get a short digest
/// that keeps differently named documents apart. The result is deterministic.
pub fn document_id_for_name(name: &str) -> Result<DocumentId> {
    let words: Vec<String> = name
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_ascii_lowercase)
        .collect();
    let mut slug = words.join("_");
    if slug.is_empty() || !name.is_ascii() {
        if slug.is_empty() {
            slug.push_str("document");
        }
        let digest: String = opencad_core::sha256_hex(name.as_bytes())
            .chars()
            .take(8)
            .collect();
        slug = format!("{slug}_{digest}");
    }
    DocumentId::new(format!("doc:{slug}"))
}

/// Write an empty document at exactly `request.path`.
pub fn create_empty_document(request: &NewDocument) -> Result<CreatedDocument> {
    let name = request.name.trim();
    if name.is_empty() || name.chars().any(char::is_control) {
        return Err(OpenCadError::validation(
            "document name must be non-empty text on one line",
        ));
    }
    let id = match &request.document_id {
        Some(id) => DocumentId::new(id.as_str())?,
        None => document_id_for_name(name)?,
    };
    let metadata = match request.kind {
        DocumentKind::Part => DocumentMetadata::new(id, name),
        DocumentKind::Assembly => DocumentMetadata::new_assembly(id, name),
        DocumentKind::Drawing => DocumentMetadata::new_drawing(id, name),
    };
    let doc = OcadDocument::new(metadata);
    let path = Path::new(&request.path);
    let packed = path
        .extension()
        .is_some_and(|extension| extension == "ocad");
    reserve(path, packed)?;
    if let Err(error) = write_ocad(path, &doc) {
        // Only the target reserved above is removed, so a retry can succeed.
        let _ = if packed {
            fs::remove_file(path)
        } else {
            fs::remove_dir_all(path)
        };
        return Err(error);
    }
    Ok(CreatedDocument {
        created: request.path.clone(),
        document_id: doc.metadata.id.as_str().to_string(),
        name: doc.metadata.name,
    })
}

/// Desktop route: an empty part in an expanded directory, which is what the
/// app opens. `.ocad.d` is completed when the chosen path lacks it.
pub fn create_empty_part(path: &str, name: &str) -> Result<CreatedDocument> {
    let file_name = Path::new(path).file_name().and_then(|name| name.to_str());
    if !file_name.is_some_and(|file| !file.starts_with('.')) {
        return Err(OpenCadError::validation(format!(
            "'{path}' does not name a new document"
        )));
    }
    let base = path.trim_end_matches(['/', '\\']);
    let path = if base.ends_with(EXPANDED_SUFFIX) {
        base.to_string()
    } else {
        format!(
            "{}{EXPANDED_SUFFIX}",
            base.strip_suffix(".ocad").unwrap_or(base)
        )
    };
    create_empty_document(&NewDocument {
        path,
        kind: DocumentKind::Part,
        document_id: None,
        name: name.to_string(),
    })
}

/// Claim `path` for this document. Creation fails if anything is there,
/// including a dangling link, so nothing can be overwritten.
fn reserve(path: &Path, packed: bool) -> Result<()> {
    let shown = path.display();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|error| {
            OpenCadError::Other(format!("cannot create '{}': {error}", parent.display()))
        })?;
    }
    let reserved = if packed {
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .map(drop)
    } else {
        fs::create_dir(path)
    };
    reserved.map_err(|error| match error.kind() {
        std::io::ErrorKind::AlreadyExists => OpenCadError::validation(format!(
            "'{shown}' already exists; a new document never overwrites"
        )),
        _ => OpenCadError::Other(format!("cannot create '{shown}': {error}")),
    })
}
