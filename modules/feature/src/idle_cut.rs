//! MCAD-P17-052: cuts whose tool does not reach the body they cut.

use opencad_core::{Result, ValidationMessage};
use opencad_geometry::{BooleanOp, ExtrudeOperation, GeometryKernel, RevolveOperation};

use crate::feature::FeatureDefinition;
use crate::pattern::PatternOperation;
use crate::regenerate::PartModel;

/// Largest share of the volume that counts as nothing: rounding of the kernel's
/// volume integrals, 0.1 mm³ for a body of 1 m³.
const NOTHING: f64 = 1e-10;

/// The feature whose body this definition cuts, if it only takes material away.
fn cut_target(definition: &FeatureDefinition) -> Option<&str> {
    use FeatureDefinition as F;
    let (cuts, target) = match definition {
        F::Hole(def) => (true, Some(&def.target_feature)),
        F::StandardHole(def) => (true, Some(&def.hole.target_feature)),
        F::SeatedStandardHole(def) => (true, Some(&def.target_feature)),
        F::Extrude(def) => (
            def.operation == ExtrudeOperation::Cut,
            def.target_feature.as_ref(),
        ),
        F::Revolve(def) => (
            def.operation == RevolveOperation::Cut,
            def.target_feature.as_ref(),
        ),
        F::Sweep(def) => (
            def.operation == ExtrudeOperation::Cut,
            def.target_feature.as_ref(),
        ),
        F::HelixSweep(def) => (
            def.operation == ExtrudeOperation::Cut,
            def.target_feature.as_ref(),
        ),
        F::Loft(def) => (
            def.operation == ExtrudeOperation::Cut,
            def.target_feature.as_ref(),
        ),
        F::ImportedSolid(def) => (
            def.operation == ExtrudeOperation::Cut,
            def.target_feature.as_ref(),
        ),
        F::LinearPattern(def) => (
            def.operation == PatternOperation::Cut,
            def.target_feature.as_ref(),
        ),
        F::CircularPattern(def) => (
            def.operation == PatternOperation::Cut,
            def.target_feature.as_ref(),
        ),
        F::MirrorPattern(def) => (
            def.operation == PatternOperation::Cut,
            def.target_feature.as_ref(),
        ),
        F::BodyBoolean(def) => (
            def.operation == BooleanOp::Subtract,
            Some(&def.target_feature),
        ),
        _ => return None,
    };
    target.filter(|_| cuts).map(String::as_str)
}

impl PartModel {
    /// One warning for each active cut that leaves its body as it was.
    ///
    /// Reads the outputs of a finished regeneration; features without one are
    /// left out.
    pub fn idle_cut_warnings<K: GeometryKernel>(
        &self,
        kernel: &K,
    ) -> Result<Vec<ValidationMessage>> {
        let volume = |id: &str| -> Result<Option<f64>> {
            let body = self.outputs.get(id).and_then(|o| o.body.as_ref());
            body.map(|body| kernel.mass_properties(body, 1.).map(|mass| mass.volume_m3))
                .transpose()
        };
        let mut warnings = Vec::new();
        for id in self.graph.ordered_ids() {
            let Some(node) = self.nodes.get(id).filter(|node| !node.suppressed) else {
                continue;
            };
            let Some(target) = cut_target(&node.definition) else {
                continue;
            };
            let (Some(before), Some(after)) = (volume(target)?, volume(id)?) else {
                continue;
            };
            if (before - after).abs() <= NOTHING * before.abs() {
                warnings.push(
                    ValidationMessage::warning(
                        "cut_removes_nothing",
                        format!(
                            "feature '{id}' removes nothing from '{target}': its shape does not reach that body; check the position, size and direction"
                        ),
                    )
                    .with_target(id.clone()),
                );
            }
        }
        Ok(warnings)
    }

    /// Whether any active feature takes material away.
    pub fn has_cuts(&self) -> bool {
        self.nodes
            .values()
            .any(|node| !node.suppressed && cut_target(&node.definition).is_some())
    }
}
