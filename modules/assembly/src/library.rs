//! Part library manifests and project library tables (ADR-113, MCAD-P18-002).
//!
//! These are pure data types with deterministic JSON serialization and
//! validation. Nothing here touches the filesystem or resolves documents:
//! pins are computed by MCAD-P18-003, and resolution through assembly
//! regeneration is added in MCAD-P18-004.
//!
//! * `library.ocad-lib.json` ([`LibraryManifest`]) lists a library's entries
//!   and the parameters each entry exposes to consuming instances.
//! * `musubicad-lib-table.json` ([`LibraryTable`]) maps project nicknames to
//!   pinned library directories inside an explicit project root.

use std::collections::BTreeSet;

use opencad_core::{DocumentId, LengthUnit, OpenCadError, Result};
use serde::{Deserialize, Serialize};

use crate::component::Component;

/// File name of a library manifest inside a library directory.
pub const LIBRARY_MANIFEST_FILE: &str = "library.ocad-lib.json";
/// File name of a project library table at an explicit project root.
pub const LIBRARY_TABLE_FILE: &str = "musubicad-lib-table.json";
/// Schema tag written into every library manifest.
pub const LIBRARY_MANIFEST_SCHEMA: &str = "musubicad.library/1";
/// Schema tag written into every library table.
pub const LIBRARY_TABLE_SCHEMA: &str = "musubicad.lib-table/1";

/// Maximum entries in one library and libraries in one table. Bounds keep
/// validation and later resolution budgets explicit.
pub const MAX_LIBRARY_ENTRIES: usize = 4096;
pub const MAX_TABLE_LIBRARIES: usize = 256;
pub const MAX_EXPOSED_PARAMETERS: usize = 64;
pub const MAX_ALLOWED_VALUES: usize = 256;
/// Most parameter overrides one instance may carry.
pub const MAX_PARAMETER_OVERRIDES: usize = MAX_EXPOSED_PARAMETERS;

/// Unit kind of an exposed parameter. Every value must carry an explicit unit
/// of this kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExposedUnitKind {
    Length,
    Angle,
}

/// A unit-bearing literal such as `"3 mm"` or `"30 deg"`, admitted for a
/// declared unit kind. Expressions, bare numbers and parameter references are
/// refused: overrides must be explicit values.
pub fn parse_unit_literal(text: &str, kind: ExposedUnitKind) -> Result<f64> {
    let trimmed = text.trim();
    let split = trimmed
        .find(|c: char| c.is_ascii_alphabetic())
        .ok_or_else(|| {
            OpenCadError::validation(format!("value '{text}' needs an explicit {kind:?} unit"))
        })?;
    let (number, unit) = trimmed.split_at(split);
    let number = number.trim();
    if number.is_empty()
        || !number
            .chars()
            .all(|c| c.is_ascii_digit() || matches!(c, '.' | '-' | '+' | 'e' | 'E'))
    {
        return Err(OpenCadError::validation(format!(
            "value '{text}' must be a number followed by a unit"
        )));
    }
    let value: f64 = number
        .parse()
        .map_err(|_| OpenCadError::validation(format!("value '{text}' has an invalid number")))?;
    let factor = match (kind, unit) {
        (ExposedUnitKind::Length, "mm") => LengthUnit::Millimeter.to_meters_factor(),
        (ExposedUnitKind::Length, "cm") => LengthUnit::Centimeter.to_meters_factor(),
        (ExposedUnitKind::Length, "m") => LengthUnit::Meter.to_meters_factor(),
        (ExposedUnitKind::Length, "in") => LengthUnit::Inch.to_meters_factor(),
        (ExposedUnitKind::Angle, "deg") => std::f64::consts::PI / 180.0,
        (ExposedUnitKind::Angle, "rad") => 1.0,
        _ => {
            return Err(OpenCadError::validation(format!(
            "value '{text}' does not use a {kind:?} unit (length: mm, cm, m, in; angle: deg, rad)"
        )))
        }
    };
    let si = value * factor;
    if !si.is_finite() {
        return Err(OpenCadError::validation(format!(
            "value '{text}' is not finite"
        )));
    }
    Ok(si)
}

/// One parameter a library entry lets consuming instances override.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExposedParameter {
    pub name: String,
    pub unit: ExposedUnitKind,
    /// Explicit admitted values; mutually exclusive with `min`/`max`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allowed: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<String>,
}

impl ExposedParameter {
    pub fn validate(&self) -> Result<()> {
        validate_name("exposed parameter", &self.name)?;
        let ranged = self.min.is_some() || self.max.is_some();
        match (self.allowed.is_empty(), ranged) {
            (false, true) => {
                return Err(self.error("declares both 'allowed' and 'min'/'max'"));
            }
            (true, false) => {
                return Err(self.error("needs an 'allowed' list or a 'min'/'max' range"));
            }
            _ => {}
        }
        if self.allowed.len() > MAX_ALLOWED_VALUES {
            return Err(self.error("has too many allowed values"));
        }
        let mut seen = Vec::with_capacity(self.allowed.len());
        for value in &self.allowed {
            let si = parse_unit_literal(value, self.unit).map_err(|e| self.wrap(e))?;
            // Tolerance-based duplicate detection; never exact float equality.
            if seen.iter().any(|other: &f64| same_value(*other, si)) {
                return Err(self.error(&format!("lists '{value}' twice")));
            }
            seen.push(si);
        }
        if ranged {
            let (Some(min), Some(max)) = (&self.min, &self.max) else {
                return Err(self.error("needs both 'min' and 'max'"));
            };
            let lo = parse_unit_literal(min, self.unit).map_err(|e| self.wrap(e))?;
            let hi = parse_unit_literal(max, self.unit).map_err(|e| self.wrap(e))?;
            if lo >= hi {
                return Err(self.error("'min' must be less than 'max'"));
            }
        }
        Ok(())
    }

    /// Whether `value` (a unit-bearing literal) is admitted by this parameter.
    pub fn admits(&self, value: &str) -> Result<f64> {
        let si = parse_unit_literal(value, self.unit).map_err(|e| self.wrap(e))?;
        if !self.allowed.is_empty() {
            for allowed in &self.allowed {
                if same_value(parse_unit_literal(allowed, self.unit)?, si) {
                    return Ok(si);
                }
            }
            return Err(self.error(&format!("does not allow '{value}'")));
        }
        let lo = parse_unit_literal(self.min.as_deref().unwrap_or_default(), self.unit)?;
        let hi = parse_unit_literal(self.max.as_deref().unwrap_or_default(), self.unit)?;
        let tol = value_tolerance(lo.abs().max(hi.abs()));
        if si < lo - tol || si > hi + tol {
            return Err(self.error(&format!(
                "value '{value}' is outside {}..{}",
                self.min.as_deref().unwrap_or_default(),
                self.max.as_deref().unwrap_or_default()
            )));
        }
        Ok(si)
    }

    fn error(&self, message: &str) -> OpenCadError {
        OpenCadError::validation(format!("exposed parameter '{}' {message}", self.name))
    }

    fn wrap(&self, error: OpenCadError) -> OpenCadError {
        OpenCadError::validation(format!("exposed parameter '{}': {error}", self.name))
    }
}

/// Relative tolerance for comparing admitted values: 1e-9 of magnitude, with a
/// 1e-12 SI floor (1 pm / 1 prad), far below any manufacturing tolerance.
fn value_tolerance(magnitude: f64) -> f64 {
    (magnitude * 1e-9).max(1e-12)
}

fn same_value(a: f64, b: f64) -> bool {
    (a - b).abs() <= value_tolerance(a.abs().max(b.abs()))
}

/// One part or assembly document published by a library.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LibraryEntry {
    pub entry: String,
    /// Document path relative to the library directory (ADR-003 lexical rules).
    pub path: String,
    pub document: DocumentId,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exposed_parameters: Vec<ExposedParameter>,
}

impl LibraryEntry {
    pub fn validate(&self) -> Result<()> {
        validate_name("library entry", &self.entry)?;
        validate_library_path(&self.path).map_err(|e| {
            OpenCadError::validation(format!("library entry '{}': {e}", self.entry))
        })?;
        if self.exposed_parameters.len() > MAX_EXPOSED_PARAMETERS {
            return Err(OpenCadError::validation(format!(
                "library entry '{}' exposes too many parameters",
                self.entry
            )));
        }
        let mut names = BTreeSet::new();
        for parameter in &self.exposed_parameters {
            parameter.validate().map_err(|e| {
                OpenCadError::validation(format!("library entry '{}': {e}", self.entry))
            })?;
            if !names.insert(parameter.name.as_str()) {
                return Err(OpenCadError::validation(format!(
                    "library entry '{}' exposes '{}' twice",
                    self.entry, parameter.name
                )));
            }
        }
        for tag in &self.tags {
            if tag.trim().is_empty() || tag.chars().any(char::is_control) {
                return Err(OpenCadError::validation(format!(
                    "library entry '{}' has an empty or invalid tag",
                    self.entry
                )));
            }
        }
        Ok(())
    }

    /// The exposed parameter called `name`, if any.
    pub fn exposed(&self, name: &str) -> Option<&ExposedParameter> {
        self.exposed_parameters.iter().find(|p| p.name == name)
    }

    fn canonicalize(&mut self) {
        self.exposed_parameters.sort_by(|a, b| a.name.cmp(&b.name));
        self.tags.sort();
        self.tags.dedup();
    }
}

/// `library.ocad-lib.json`: the public catalog of one library directory.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LibraryManifest {
    pub schema: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    pub entries: Vec<LibraryEntry>,
}

impl LibraryManifest {
    pub fn validate(&self) -> Result<()> {
        if self.schema != LIBRARY_MANIFEST_SCHEMA {
            return Err(OpenCadError::validation(format!(
                "unsupported library schema '{}' (expected '{LIBRARY_MANIFEST_SCHEMA}')",
                self.schema
            )));
        }
        validate_name("library", &self.name)?;
        if self.entries.len() > MAX_LIBRARY_ENTRIES {
            return Err(OpenCadError::validation(format!(
                "library '{}' has more than {MAX_LIBRARY_ENTRIES} entries",
                self.name
            )));
        }
        let mut names = BTreeSet::new();
        let mut paths = BTreeSet::new();
        for entry in &self.entries {
            entry.validate()?;
            if !names.insert(entry.entry.as_str()) {
                return Err(OpenCadError::validation(format!(
                    "library '{}' lists entry '{}' twice",
                    self.name, entry.entry
                )));
            }
            if !paths.insert(entry.path.as_str()) {
                return Err(OpenCadError::validation(format!(
                    "library '{}' lists path '{}' twice",
                    self.name, entry.path
                )));
            }
        }
        Ok(())
    }

    /// The entry called `name`, if any.
    pub fn entry(&self, name: &str) -> Option<&LibraryEntry> {
        self.entries.iter().find(|e| e.entry == name)
    }

    /// Parse and validate manifest JSON. Unknown fields are refused.
    pub fn from_json(text: &str) -> Result<Self> {
        let manifest: Self = serde_json::from_str(text)
            .map_err(|e| OpenCadError::validation(format!("invalid library manifest: {e}")))?;
        manifest.validate()?;
        Ok(manifest)
    }

    /// Canonical JSON: entries, parameters and tags sorted; two-space indent;
    /// trailing newline. Equal manifests always produce identical bytes.
    pub fn to_canonical_json(&self) -> Result<String> {
        self.validate()?;
        let mut canonical = self.clone();
        for entry in &mut canonical.entries {
            entry.canonicalize();
        }
        canonical.entries.sort_by(|a, b| a.entry.cmp(&b.entry));
        Ok(serde_json::to_string_pretty(&canonical)? + "\n")
    }
}

/// A `sha256:` content pin for a library (computed by MCAD-P18-003).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct LibraryRevision(String);

impl LibraryRevision {
    pub fn new(text: impl Into<String>) -> Result<Self> {
        let text = text.into();
        let valid = text.strip_prefix("sha256:").is_some_and(|hex| {
            hex.len() == 64 && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        });
        if !valid {
            return Err(OpenCadError::validation(format!(
                "library revision '{text}' must be 'sha256:' followed by 64 lowercase hex digits"
            )));
        }
        Ok(Self(text))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for LibraryRevision {
    type Error = OpenCadError;
    fn try_from(value: String) -> Result<Self> {
        Self::new(value)
    }
}

impl From<LibraryRevision> for String {
    fn from(value: LibraryRevision) -> Self {
        value.0
    }
}

/// One pinned library in a project table.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LibraryTableEntry {
    pub nickname: String,
    /// Library directory relative to the explicit project root.
    pub path: String,
    pub revision: LibraryRevision,
}

/// `musubicad-lib-table.json`: the libraries one project depends on.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LibraryTable {
    pub schema: String,
    pub libraries: Vec<LibraryTableEntry>,
}

impl LibraryTable {
    pub fn validate(&self) -> Result<()> {
        if self.schema != LIBRARY_TABLE_SCHEMA {
            return Err(OpenCadError::validation(format!(
                "unsupported library table schema '{}' (expected '{LIBRARY_TABLE_SCHEMA}')",
                self.schema
            )));
        }
        if self.libraries.len() > MAX_TABLE_LIBRARIES {
            return Err(OpenCadError::validation(format!(
                "library table has more than {MAX_TABLE_LIBRARIES} libraries"
            )));
        }
        let mut nicknames = BTreeSet::new();
        let mut paths = BTreeSet::new();
        for library in &self.libraries {
            validate_name("library nickname", &library.nickname)?;
            validate_library_path(&library.path).map_err(|e| {
                OpenCadError::validation(format!("library '{}': {e}", library.nickname))
            })?;
            if !nicknames.insert(library.nickname.as_str()) {
                return Err(OpenCadError::validation(format!(
                    "library table lists nickname '{}' twice",
                    library.nickname
                )));
            }
            if !paths.insert(
                library
                    .path
                    .replace('\\', "/")
                    .trim_end_matches('/')
                    .to_string(),
            ) {
                return Err(OpenCadError::validation(format!(
                    "library table lists path '{}' twice",
                    library.path
                )));
            }
        }
        Ok(())
    }

    /// The table entry for `nickname`, if any.
    pub fn library(&self, nickname: &str) -> Option<&LibraryTableEntry> {
        self.libraries.iter().find(|l| l.nickname == nickname)
    }

    pub fn from_json(text: &str) -> Result<Self> {
        let table: Self = serde_json::from_str(text)
            .map_err(|e| OpenCadError::validation(format!("invalid library table: {e}")))?;
        table.validate()?;
        Ok(table)
    }

    /// Canonical JSON with libraries sorted by nickname and a trailing newline.
    pub fn to_canonical_json(&self) -> Result<String> {
        self.validate()?;
        let mut canonical = self.clone();
        canonical
            .libraries
            .sort_by(|a, b| a.nickname.cmp(&b.nickname));
        Ok(serde_json::to_string_pretty(&canonical)? + "\n")
    }
}

/// A `nickname:entry` reference, as written by users and agents.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LibraryRef {
    pub nickname: String,
    pub entry: String,
}

impl LibraryRef {
    pub fn parse(text: &str) -> Result<Self> {
        let (nickname, entry) = text.split_once(':').ok_or_else(|| {
            OpenCadError::validation(format!(
                "library reference '{text}' must be 'nickname:entry'"
            ))
        })?;
        validate_name("library nickname", nickname)?;
        validate_name("library entry", entry)?;
        Ok(Self {
            nickname: nickname.to_string(),
            entry: entry.to_string(),
        })
    }
}

impl std::fmt::Display for LibraryRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}:{}", self.nickname, self.entry)
    }
}

/// Structural check of one instance's parameter overrides, without the
/// library: names follow the library name rules and every value is an
/// explicit length or angle literal. Admission against the entry's exposed
/// parameters happens when the library is resolved.
pub fn validate_parameter_overrides(
    overrides: &std::collections::BTreeMap<String, String>,
) -> Result<()> {
    if overrides.len() > MAX_PARAMETER_OVERRIDES {
        return Err(OpenCadError::validation(format!(
            "an instance may override at most {MAX_PARAMETER_OVERRIDES} parameters"
        )));
    }
    for (name, value) in overrides {
        validate_name("overridden parameter", name)?;
        let literal = value.len() <= 128
            && (parse_unit_literal(value, ExposedUnitKind::Length).is_ok()
                || parse_unit_literal(value, ExposedUnitKind::Angle).is_ok());
        if !literal {
            return Err(OpenCadError::validation(format!(
                "override '{name}' = '{value}' must be an explicit length or angle value \
                 such as '8 mm' or '30 deg'"
            )));
        }
    }
    Ok(())
}

/// Lexical rules for every path stored in library files: the ADR-003 rules
/// (relative, no `..`, root or drive components) plus `/` as the only
/// separator. Backslashes are refused so the same file means the same path,
/// and hashes into the same pin, on every operating system.
pub fn validate_library_path(path: &str) -> Result<()> {
    if path.contains('\\') {
        return Err(OpenCadError::validation(format!(
            "library path '{path}' must use '/' as its separator"
        )));
    }
    Component::validate_source_path(path)
}

/// Library, entry, nickname and parameter names: `[a-z0-9_]+`, at most 64 bytes.
fn validate_name(what: &str, name: &str) -> Result<()> {
    let valid = !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'_'));
    if valid {
        Ok(())
    } else {
        Err(OpenCadError::validation(format!(
            "{what} name '{name}' must match [a-z0-9_]+ (at most 64 characters)"
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PIN: &str = "sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    fn manifest_json() -> String {
        r#"{
  "schema": "musubicad.library/1",
  "name": "fasteners",
  "description": "ISO metric fasteners",
  "entries": [
    {
      "entry": "iso4762_screw",
      "path": "iso4762_screw.ocad.d",
      "document": "doc:iso4762_screw",
      "description": "Socket head cap screw",
      "tags": ["screw", "iso4762"],
      "exposed_parameters": [
        { "name": "length", "unit": "length", "min": "4 mm", "max": "60 mm" },
        { "name": "nominal_d", "unit": "length", "allowed": ["3 mm", "4 mm", "5 mm"] }
      ]
    },
    {
      "entry": "hex_nut",
      "path": "nuts/hex_nut.ocad.d",
      "document": "doc:hex_nut"
    }
  ]
}"#
        .to_string()
    }

    fn table_json() -> String {
        format!(
            r#"{{"schema":"musubicad.lib-table/1","libraries":[
                {{"nickname":"motors","path":"libs/motors","revision":"{PIN}"}},
                {{"nickname":"fasteners","path":"libs/fasteners","revision":"{PIN}"}}]}}"#
        )
    }

    #[test]
    fn manifest_round_trips_to_identical_canonical_bytes() {
        let manifest = LibraryManifest::from_json(&manifest_json()).expect("manifest");
        let first = manifest.to_canonical_json().expect("json");
        let reparsed = LibraryManifest::from_json(&first).expect("reparse");
        assert_eq!(reparsed.to_canonical_json().expect("json"), first);
        // Entries, tags and parameters are sorted regardless of input order.
        let hex = first.find("\"hex_nut\"").expect("hex");
        let screw = first.find("\"iso4762_screw\"").expect("screw");
        assert!(hex < screw);
        assert!(first.find("\"iso4762\"").expect("tag") < first.find("\"screw\"").expect("tag"));
        assert!(first.ends_with("}\n"));
        assert!(manifest.entry("hex_nut").is_some());
    }

    #[test]
    fn table_round_trips_sorted_by_nickname() {
        let table = LibraryTable::from_json(&table_json()).expect("table");
        let json = table.to_canonical_json().expect("json");
        assert!(json.find("fasteners").expect("a") < json.find("motors").expect("b"));
        assert_eq!(
            LibraryTable::from_json(&json)
                .expect("reparse")
                .to_canonical_json()
                .expect("json"),
            json
        );
        assert_eq!(table.library("motors").expect("motors").path, "libs/motors");
    }

    fn manifest_with(edit: impl FnOnce(&mut serde_json::Value)) -> Result<LibraryManifest> {
        let mut value: serde_json::Value = serde_json::from_str(&manifest_json()).expect("json");
        edit(&mut value);
        LibraryManifest::from_json(&value.to_string())
    }

    fn refused(result: Result<LibraryManifest>, needle: &str) {
        let message = result.expect_err("must refuse").to_string();
        assert!(message.contains(needle), "{message}");
    }

    #[test]
    fn manifest_refuses_bad_names_duplicates_and_escapes() {
        refused(
            manifest_with(|v| v["schema"] = "musubicad.library/2".into()),
            "schema",
        );
        refused(
            manifest_with(|v| v["name"] = "Fasteners".into()),
            "[a-z0-9_]+",
        );
        refused(
            manifest_with(|v| v["entries"][1]["entry"] = "iso4762_screw".into()),
            "twice",
        );
        refused(
            manifest_with(|v| v["entries"][1]["path"] = "iso4762_screw.ocad.d".into()),
            "twice",
        );
        refused(
            manifest_with(|v| v["entries"][1]["path"] = "../x.ocad.d".into()),
            "forbidden",
        );
        refused(
            manifest_with(|v| v["entries"][1]["path"] = "/abs.ocad.d".into()),
            "relative",
        );
        refused(
            manifest_with(|v| v["entries"][1]["path"] = "C:/x.ocad.d".into()),
            "relative",
        );
        refused(
            manifest_with(|v| v["entries"][0]["tags"][0] = " ".into()),
            "tag",
        );
        refused(
            manifest_with(|v| v["surprise"] = true.into()),
            "unknown field",
        );
    }

    #[test]
    fn exposed_parameters_need_explicit_units_and_a_coherent_domain() {
        let p = "/entries/0/exposed_parameters";
        let set = |field: &'static str, value: serde_json::Value| {
            move |v: &mut serde_json::Value| {
                *v.pointer_mut(&format!("{p}/0/{field}")).expect("field") = value;
            }
        };
        refused(manifest_with(set("min", "4".into())), "explicit");
        refused(manifest_with(set("min", "4 deg".into())), "does not use");
        refused(
            manifest_with(set("min", "length * 2 mm".into())),
            "number followed",
        );
        refused(manifest_with(set("min", "60 mm".into())), "less than");
        refused(manifest_with(set("unit", "mass".into())), "unknown variant");
        refused(
            manifest_with(|v| {
                v.pointer_mut(&format!("{p}/0")).expect("p")["allowed"] = vec!["4 mm"].into();
            }),
            "both",
        );
        refused(
            manifest_with(|v| {
                let entry = v.pointer_mut(&format!("{p}/0")).expect("p");
                entry.as_object_mut().expect("obj").remove("max");
            }),
            "both 'min' and 'max'",
        );
        refused(
            manifest_with(|v| {
                let entry = v.pointer_mut(&format!("{p}/1")).expect("p");
                entry["allowed"] = vec!["3 mm", "0.3 cm"].into();
            }),
            "twice",
        );
        refused(
            manifest_with(|v| {
                let entry = v.pointer_mut(&format!("{p}/1")).expect("p");
                entry.as_object_mut().expect("obj").remove("allowed");
            }),
            "needs an 'allowed'",
        );
        refused(
            manifest_with(|v| *v.pointer_mut(&format!("{p}/1/name")).expect("n") = "length".into()),
            "twice",
        );
    }

    #[test]
    fn admits_checks_units_sets_and_ranges_with_tolerance() {
        let manifest = LibraryManifest::from_json(&manifest_json()).expect("manifest");
        let screw = manifest.entry("iso4762_screw").expect("screw");
        let length = screw.exposed("length").expect("length");
        let diameter = screw.exposed("nominal_d").expect("d");
        assert!((length.admits("12 mm").expect("12") - 0.012).abs() < 1e-15);
        assert!(length.admits("6 cm").is_ok(), "upper bound is inclusive");
        assert!(
            length.admits("60.0000000001 mm").is_ok(),
            "within tolerance"
        );
        assert!(length.admits("61 mm").is_err());
        assert!(length.admits("3.9 mm").is_err());
        assert!(length.admits("12").is_err());
        assert!(length.admits("12 deg").is_err());
        assert!(diameter.admits("0.4 cm").is_ok(), "unit conversion");
        assert!(diameter.admits("3.5 mm").is_err());
        assert!(screw.exposed("thread_pitch").is_none());
    }

    #[test]
    fn unit_literals_convert_and_refuse_non_finite_values() {
        let deg = parse_unit_literal("90 deg", ExposedUnitKind::Angle).expect("deg");
        assert!((deg - std::f64::consts::FRAC_PI_2).abs() < 1e-12);
        assert!(
            (parse_unit_literal("1 in", ExposedUnitKind::Length).expect("in") - 0.0254).abs()
                < 1e-15
        );
        assert!(parse_unit_literal("1e400 mm", ExposedUnitKind::Length).is_err());
        assert!(parse_unit_literal("mm", ExposedUnitKind::Length).is_err());
        assert!(parse_unit_literal("3 mmm", ExposedUnitKind::Length).is_err());
    }

    #[test]
    fn table_refuses_bad_pins_duplicates_and_escapes() {
        let edit = |f: &dyn Fn(&mut serde_json::Value)| {
            let mut v: serde_json::Value = serde_json::from_str(&table_json()).expect("json");
            f(&mut v);
            LibraryTable::from_json(&v.to_string())
                .expect_err("must refuse")
                .to_string()
        };
        assert!(edit(&|v| v["schema"] = "x".into()).contains("schema"));
        assert!(
            edit(&|v| v["libraries"][0]["revision"] = "sha256:ABC".into()).contains("64 lowercase")
        );
        assert!(
            edit(&|v| v["libraries"][0]["revision"] = PIN.replace("sha256", "md5").into())
                .contains("sha256")
        );
        assert!(edit(&|v| v["libraries"][0]["nickname"] = "fasteners".into()).contains("twice"));
        assert!(edit(&|v| v["libraries"][0]["path"] = "libs/fasteners/".into()).contains("twice"));
        assert!(edit(&|v| v["libraries"][0]["path"] = "../shared".into()).contains("forbidden"));
        assert!(edit(&|v| v["libraries"][0]["nickname"] = "my-lib".into()).contains("[a-z0-9_]+"));
    }

    #[test]
    fn library_refs_parse_nickname_and_entry() {
        let r = LibraryRef::parse("fasteners:iso4762_screw").expect("ref");
        assert_eq!(r.to_string(), "fasteners:iso4762_screw");
        assert!(LibraryRef::parse("fasteners").is_err());
        assert!(LibraryRef::parse("fasteners:ISO").is_err());
        assert!(LibraryRef::parse(":x").is_err());
    }

    #[test]
    fn json_schemas_match_the_rust_contract() {
        let manifest: serde_json::Value =
            serde_json::from_str(include_str!("../../../schemas/ocad.library.schema.json"))
                .expect("manifest schema");
        let table: serde_json::Value =
            serde_json::from_str(include_str!("../../../schemas/ocad.lib-table.schema.json"))
                .expect("table schema");
        assert_eq!(
            manifest["properties"]["schema"]["const"],
            LIBRARY_MANIFEST_SCHEMA
        );
        assert_eq!(table["properties"]["schema"]["const"], LIBRARY_TABLE_SCHEMA);
        assert_eq!(
            manifest["properties"]["entries"]["maxItems"],
            MAX_LIBRARY_ENTRIES
        );
        assert_eq!(
            table["properties"]["libraries"]["maxItems"],
            MAX_TABLE_LIBRARIES
        );
        let defs = &manifest["$defs"];
        assert_eq!(
            defs["entry"]["properties"]["exposed_parameters"]["maxItems"],
            MAX_EXPOSED_PARAMETERS
        );
        assert_eq!(
            defs["exposed_parameter"]["properties"]["allowed"]["maxItems"],
            MAX_ALLOWED_VALUES
        );
        assert_eq!(defs["name"]["pattern"], "^[a-z0-9_]{1,64}$");
        // Every field the Rust types serialize is declared, and nothing else.
        let keys = |v: &serde_json::Value| -> BTreeSet<String> {
            v.as_object().expect("object").keys().cloned().collect()
        };
        let sample = LibraryManifest::from_json(&manifest_json()).expect("manifest");
        let written: serde_json::Value =
            serde_json::from_str(&sample.to_canonical_json().expect("json")).expect("value");
        assert_eq!(keys(&written), keys(&manifest["properties"]));
        assert_eq!(
            keys(&written["entries"][1]),
            keys(&defs["entry"]["properties"])
        );
        let table_sample: serde_json::Value = serde_json::from_str(
            &LibraryTable::from_json(&table_json())
                .expect("table")
                .to_canonical_json()
                .expect("json"),
        )
        .expect("value");
        assert_eq!(
            keys(&table_sample["libraries"][0]),
            keys(&table["properties"]["libraries"]["items"]["properties"])
        );
    }
}
