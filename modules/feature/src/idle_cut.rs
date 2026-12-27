//! MCAD-P17-052/054/056: cuts, and copies in cut patterns, that do not reach their body.

use opencad_core::{Result, ValidationMessage};
use opencad_geometry::{BooleanOp, ExtrudeOperation, GeometryKernel, RevolveOperation, TopoRef};

use crate::feature::FeatureDefinition;
use crate::pattern::{normalize_direction, PatternOperation};
use crate::regenerate::{PartModel, RegenSession};
use crate::topo_resolve::plane_for_face_ref;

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
    /// One warning for each active cut that leaves its body as it was, and for
    /// each cut pattern of which some copies do.
    ///
    /// Reads the outputs of a finished regeneration; features without one are
    /// left out. `semantic_refs` are those of the regeneration: they give the
    /// plane of a copy mirrored at a face.
    pub fn idle_cut_warnings<K: GeometryKernel>(
        &self,
        kernel: &K,
        semantic_refs: &[TopoRef],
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
            let nothing = NOTHING * before.abs();
            let missed = if (before - after).abs() <= nothing {
                Vec::new()
            } else {
                self.missed_copies(kernel, semantic_refs, &node.definition, target, nothing)?
            };
            if !missed.is_empty() {
                let (copies, verb, they) = match missed.as_slice() {
                    [one] => (format!("copy {one}"), "removes", "it does"),
                    many => {
                        let numbers: Vec<_> = many.iter().map(u32::to_string).collect();
                        (
                            format!("copies {}", numbers.join(", ")),
                            "remove",
                            "they do",
                        )
                    }
                };
                warnings.push(
                    ValidationMessage::warning(
                        "copy_removes_nothing",
                        format!(
                            "{copies} of pattern '{id}' {verb} nothing from '{target}': {they} not reach that body; check the count, spacing and position (copy 1 is the original)"
                        ),
                    )
                    .with_target(id.clone()),
                );
            }
            if (before - after).abs() <= nothing {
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

    /// Numbers of the copies, from 1 for the original, that do not touch `target`.
    fn missed_copies<K: GeometryKernel>(
        &self,
        kernel: &K,
        semantic_refs: &[TopoRef],
        definition: &FeatureDefinition,
        target: &str,
        nothing: f64,
    ) -> Result<Vec<u32>> {
        let body = |id: &str| self.outputs.get(id).and_then(|o| o.body.as_ref());
        let (source, count) = match definition {
            FeatureDefinition::LinearPattern(def) => (&def.source_feature, def.count),
            FeatureDefinition::CircularPattern(def) => (&def.source_feature, def.count),
            FeatureDefinition::MirrorPattern(def) => (&def.source_feature, 2),
            _ => return Ok(Vec::new()),
        };
        let (Some(target), Some(source)) = (body(target), body(source)) else {
            return Ok(Vec::new());
        };
        let mut missed = Vec::new();
        for index in 0..count {
            let copy = match definition {
                _ if index == 0 => source.clone(),
                FeatureDefinition::LinearPattern(def) => {
                    def.copy_at(kernel, source.clone(), index)?
                }
                FeatureDefinition::CircularPattern(def) => {
                    def.copy_at(kernel, source.clone(), index)?
                }
                FeatureDefinition::MirrorPattern(def) => {
                    let (origin, normal) = match &def.plane_face_ref {
                        // The face belongs to the body of its creator, which is
                        // still there, so this is the plane the pattern used.
                        Some(face) => match self.face_plane(kernel, semantic_refs, face) {
                            Ok(plane) => plane,
                            Err(_) => break,
                        },
                        None => (def.plane_origin_m, normalize_direction(def.plane_normal_m)?),
                    };
                    kernel.mirror_body(source.clone(), origin, normal)?
                }
                _ => break,
            };
            if kernel.intersection_volume(target, &copy)? <= nothing {
                missed.push(index + 1);
            }
        }
        Ok(missed)
    }

    /// Plane of a face reference on the outputs of a finished regeneration.
    fn face_plane<K: GeometryKernel>(
        &self,
        kernel: &K,
        semantic_refs: &[TopoRef],
        face_ref: &str,
    ) -> Result<([f64; 3], [f64; 3])> {
        let session = RegenSession {
            kernel,
            nodes: &self.nodes,
            sketches: &self.sketches,
            outputs: &self.outputs,
            semantic_refs,
            face_history: &[],
            face_discoveries: &[],
            edge_discoveries: &[],
            attachments: &self.attachments,
        };
        plane_for_face_ref(&session, face_ref)
    }

    /// Whether any active feature takes material away.
    pub fn has_cuts(&self) -> bool {
        self.nodes
            .values()
            .any(|node| !node.suppressed && cut_target(&node.definition).is_some())
    }
}
