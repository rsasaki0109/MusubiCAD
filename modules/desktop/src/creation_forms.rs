//! ADR-150: the state of every creation form from one build of the part.
use crate::chamfer_creation::ChamferCreationState;
use crate::edge_creation::SharedPart;
use crate::fillet_creation::FilletCreationState;
use crate::hole_creation::HoleCreationState;
use crate::loft_creation::LoftCreationState;
use crate::pattern_creation::PatternCreationState;
use crate::revolve_creation::RevolveCreationState;
use crate::shell_creation::ShellCreationState;
use crate::sweep_creation::SweepCreationState;
use opencad_core::Result;
use opencad_file::{read_ocad, OcadDocument};
use opencad_geometry::GeometryKernel;
use serde::Serialize;
use std::collections::BTreeMap;

/// What `inspect_<form>_creation` returns for each form that needs the part. A
/// form that fails is absent, with its message in `refused`.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct CreationForms {
    pub hole: Option<HoleCreationState>,
    pub revolve: Option<RevolveCreationState>,
    pub fillet: Option<FilletCreationState>,
    pub chamfer: Option<ChamferCreationState>,
    pub shell: Option<ShellCreationState>,
    pub pattern: Option<PatternCreationState>,
    pub loft: Option<LoftCreationState>,
    pub sweep: Option<SweepCreationState>,
    pub refused: BTreeMap<String, String>,
}

pub fn creation_forms_with_kernel<K: GeometryKernel>(
    doc: &OcadDocument,
    kernel: &K,
) -> CreationForms {
    fn kept<T>(refused: &mut BTreeMap<String, String>, form: &str, state: Result<T>) -> Option<T> {
        state
            .map_err(|error| refused.insert(form.into(), error.to_string()))
            .ok()
    }
    let part = &SharedPart::new(doc, kernel);
    let mut refused = BTreeMap::new();
    let r = &mut refused;
    CreationForms {
        hole: kept(r, "hole", crate::hole_creation::form_state(part)),
        revolve: kept(r, "revolve", crate::revolve_creation::form_state(part)),
        fillet: kept(r, "fillet", crate::fillet_creation::form_state(part)),
        chamfer: kept(r, "chamfer", crate::chamfer_creation::form_state(part)),
        shell: kept(r, "shell", crate::shell_creation::form_state(part)),
        pattern: kept(r, "pattern", crate::pattern_creation::form_state(part)),
        loft: kept(r, "loft", crate::loft_creation::form_state(part)),
        sweep: kept(r, "sweep", crate::sweep_creation::form_state(part)),
        refused,
    }
}

pub fn inspect_document_creation_forms(path: &str) -> Result<CreationForms> {
    Ok(creation_forms_with_kernel(
        &read_ocad(path)?,
        &opencad_kernel_occt::OcctGeometryKernel::new(),
    ))
}
