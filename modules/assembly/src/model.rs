//! Top-level assembly document model.

use std::collections::BTreeSet;

use opencad_core::{DocumentId, OpenCadError, Result};
use serde::{Deserialize, Serialize};

use crate::component::Component;
use crate::connector::{validate_connectors, Connector};
use crate::instance::Instance;
use crate::joint::{validate_joints, AssemblyJoint};
use crate::mate::Mate;
use crate::pattern::{validate_patterns, AssemblyPattern};

/// Assembly design graph: child part references and placed instances.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(
    try_from = "crate::wire::AssemblyWire",
    into = "crate::wire::AssemblyWire"
)]
pub struct AssemblyModel {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub components: Vec<Component>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub instances: Vec<Instance>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mates: Vec<Mate>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub connectors: Vec<Connector>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub patterns: Vec<AssemblyPattern>,
    /// Robot joints refining mates (ADR-030).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub joints: Vec<AssemblyJoint>,
    /// Explicit presentation configurations; never mechanical placements.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exploded_views: Vec<crate::ExplodedView>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub couplings: Vec<crate::JointCoupling>,
}

impl AssemblyModel {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn component(&self, id: &opencad_core::ComponentId) -> Option<&Component> {
        self.components.iter().find(|component| &component.id == id)
    }

    pub fn sorted_deterministic(mut self) -> Self {
        self.components
            .sort_by(|a, b| a.id.as_str().cmp(b.id.as_str()));
        self.instances
            .sort_by(|a, b| a.id.as_str().cmp(b.id.as_str()));
        self.mates.sort_by(|a, b| a.id.as_str().cmp(b.id.as_str()));
        self.connectors
            .sort_by(|a, b| a.id.as_str().cmp(b.id.as_str()));
        self.patterns
            .sort_by(|a, b| a.id.as_str().cmp(b.id.as_str()));
        self.joints.sort_by(|a, b| a.id.as_str().cmp(b.id.as_str()));
        self.couplings
            .sort_by(|a, b| a.id().as_str().cmp(b.id().as_str()));
        self.exploded_views
            .sort_by(|a, b| a.id.as_str().cmp(b.id.as_str()));
        for view in &mut self.exploded_views {
            view.offsets
                .sort_by(|a, b| a.instance_id.as_str().cmp(b.instance_id.as_str()));
        }
        for instance in &mut self.instances {
            if let Some(pose) = &mut instance.articulation {
                pose.context_constraints
                    .sort_by(|a, b| a.id.as_str().cmp(b.id.as_str()));
                pose.positions
                    .sort_by(|a, b| a.joint_id.as_str().cmp(b.joint_id.as_str()));
            }
        }
        self
    }

    pub fn validate(&self, assembly_doc_id: &DocumentId) -> Result<()> {
        self.validate_no_self_reference(assembly_doc_id)?;
        let mut component_ids = BTreeSet::new();
        for component in &self.components {
            if !component_ids.insert(component.id.as_str()) {
                return Err(OpenCadError::validation(format!(
                    "duplicate assembly component '{}'",
                    component.id
                )));
            }
            component.validate()?;
        }
        let mut instance_ids = BTreeSet::new();
        for instance in &self.instances {
            if !instance_ids.insert(instance.id.as_str()) {
                return Err(OpenCadError::validation(format!(
                    "duplicate assembly instance '{}'",
                    instance.id
                )));
            }
        }
        validate_instance_parameter_overrides(self)?;
        let instance_ids: Vec<_> = self.instances.iter().map(|i| i.id.clone()).collect();
        crate::mate::validate_mates(&self.mates, &instance_ids, &self.connectors)?;
        validate_connectors(&self.connectors, &instance_ids)?;
        validate_patterns(self)?;
        validate_joints(&self.joints, &self.mates)?;
        crate::validate_exploded_views(self)?;
        crate::validate_articulations(self)?;
        crate::ordered_couplings(self)?;
        Ok(())
    }

    /// Reject direct self-reference through `Component.source_doc`.
    pub fn validate_no_self_reference(&self, assembly_doc_id: &DocumentId) -> Result<()> {
        for component in &self.components {
            if &component.source_doc == assembly_doc_id {
                return Err(OpenCadError::validation(format!(
                    "component '{}' references the assembly document itself (cycle)",
                    component.id
                )));
            }
        }
        Ok(())
    }
}

/// Structural rules for per-instance parameter overrides (ADR-113 §4): only
/// instances of `library_part` components may carry them, and each must be
/// a well-formed name and explicit unit-bearing literal. Admission against
/// the library entry happens at regeneration.
pub fn validate_instance_parameter_overrides(model: &AssemblyModel) -> Result<()> {
    for instance in &model.instances {
        if instance.parameter_overrides.is_empty() {
            continue;
        }
        let is_library = model
            .component(&instance.component)
            .is_some_and(|c| c.source_kind == crate::ComponentSourceKind::LibraryPart);
        if !is_library {
            return Err(OpenCadError::validation(format!(
                "instance '{}' overrides parameters, but only instances of library part \
                 components can",
                instance.id
            )));
        }
        crate::library::validate_parameter_overrides(&instance.parameter_overrides)
            .map_err(|e| e.with_context(format!("instance '{}'", instance.id)))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::instance::{Instance, Placement};
    use opencad_core::{ComponentId, DocumentId, InstanceId};
    use opencad_geometry::RigidTransform;

    #[test]
    fn assembly_model_round_trip() -> Result<()> {
        let model = AssemblyModel {
            components: vec![Component::new(
                ComponentId::new("component:bracket")?,
                "parts/bracket.ocad.d",
                DocumentId::new("doc:bracket_001")?,
            )],
            instances: vec![Instance::new(
                InstanceId::new("instance:left")?,
                ComponentId::new("component:bracket")?,
                Placement::new(RigidTransform::identity()),
                "Left",
            )],
            mates: Vec::new(),
            connectors: Vec::new(),
            patterns: Vec::new(),
            joints: Vec::new(),
            exploded_views: Vec::new(),
            couplings: Vec::new(),
        };
        let json = serde_json::to_string(&model).expect("serialize");
        let restored: AssemblyModel = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(model, restored);
        Ok(())
    }

    #[test]
    fn self_reference_rejected() -> Result<()> {
        let assembly_id = DocumentId::new("doc:assembly_001")?;
        let model = AssemblyModel {
            components: vec![Component::new(
                ComponentId::new("component:self")?,
                "self.ocad.d",
                assembly_id.clone(),
            )],
            instances: Vec::new(),
            mates: Vec::new(),
            connectors: Vec::new(),
            patterns: Vec::new(),
            joints: Vec::new(),
            exploded_views: Vec::new(),
            couplings: Vec::new(),
        };
        assert!(model.validate_no_self_reference(&assembly_id).is_err());
        Ok(())
    }
}
