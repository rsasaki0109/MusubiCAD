//! Extrude boss/cut/join feature (Task-089+).

use serde::{Deserialize, Serialize};

use opencad_core::{Length, OpenCadError, Result};
use opencad_geometry::{
    BooleanOp, ExtrudeExtent, ExtrudeOperation, ForwardExtrude, GeometryKernel, KernelBody,
    SketchPlacement,
};

use crate::feature::{Feature, FeatureDefinition, FeatureNode, FeatureOutput, RegenContext};
use crate::sketch_bridge::{extrude_direction_for_operation, profile_to_solved_with_context};

/// Extrude feature parameters.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExtrudeFeature {
    /// Feature id of the parent sketch feature.
    pub sketch_feature: String,
    /// Closed profile reference (e.g. `sketch:base/profile:outer`).
    pub profile_ref: String,
    pub extent: ExtrudeExtent,
    pub operation: ExtrudeOperation,
    /// Parametric length expression resolved before regeneration (e.g. `thickness`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub length_expr: Option<String>,
    /// Target body feature for cut/join operations.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_feature: Option<String>,
}

/// Length of a through-all cut that runs along `direction`, a unit vector, from
/// a plane through `origin_m`: past the farthest corner of the body's bounding
/// box, by 1 mm and 0.1 %. When the body lies behind the plane there is nothing
/// to cut, and any length will do.
fn through_all_length(
    kernel: &dyn GeometryKernel,
    target: &KernelBody,
    origin_m: [f64; 3],
    direction: [f64; 3],
) -> Result<Length> {
    let bounds = kernel.bounding_box(target)?;
    let farthest: f64 = (0..3)
        .map(|i| {
            let along = |corner: f64| (corner - origin_m[i]) * direction[i];
            along(bounds.min[i]).max(along(bounds.max[i]))
        })
        .sum();
    if !farthest.is_finite() {
        return Err(OpenCadError::validation(
            "through-all cut needs a body with finite bounds",
        ));
    }
    Ok(Length::from_meters(farthest.max(0.) * 1.001 + 1e-3))
}

/// `extent` of a cut with its through-all sides as lengths that pass `target`
/// from a plane through `origin_m`. Other extents stay as they are.
pub fn bounded_extent(
    kernel: &dyn GeometryKernel,
    extent: &ExtrudeExtent,
    target: &KernelBody,
    origin_m: [f64; 3],
    direction: [f64; 3],
) -> Result<ExtrudeExtent> {
    let ahead = || through_all_length(kernel, target, origin_m, direction);
    let behind = || through_all_length(kernel, target, origin_m, direction.map(|d| -d));
    Ok(match extent {
        ExtrudeExtent::ThroughAll => ExtrudeExtent::Distance { length: ahead()? },
        ExtrudeExtent::ReversedThroughAll => ExtrudeExtent::Reversed { length: behind()? },
        ExtrudeExtent::ThroughAllBothSides => ExtrudeExtent::TwoSided {
            length: ahead()?,
            back_length: behind()?,
            back_length_expr: None,
        },
        other => other.clone(),
    })
}

/// Extrude feature executor wired to `GeometryKernel`.
#[derive(Debug, Default)]
pub struct ExtrudeFeatureExecutor;

impl Feature for ExtrudeFeatureExecutor {
    fn feature_type(&self) -> &'static str {
        "extrude"
    }

    fn execute(&self, node: &FeatureNode, ctx: &dyn RegenContext) -> Result<FeatureOutput> {
        let FeatureDefinition::Extrude(def) = &node.definition else {
            return Err(OpenCadError::validation(format!(
                "expected extrude feature, got {}",
                node.definition.feature_type()
            )));
        };

        let sketch = ctx.sketch_for_feature(def.sketch_feature.as_str())?;
        let mut solved = profile_to_solved_with_context(sketch, &def.profile_ref, ctx)?;
        if solved.cubic_bezier.is_some()
            && (!matches!(def.operation, ExtrudeOperation::NewBody) || def.target_feature.is_some())
        {
            return Err(OpenCadError::validation(
                "closed cubic supports NewBody extrusion only",
            ));
        }
        let kernel = ctx.kernel();
        let target_body = def
            .target_feature
            .as_ref()
            .map(|id| ctx.body_for_feature(id.as_str()))
            .transpose()?;
        let plane = solved.placement.unwrap_or_else(SketchPlacement::global_xy);
        let direction = extrude_direction_for_operation(sketch, ctx, def.operation)?;
        let extent = match (def.operation, &target_body) {
            (ExtrudeOperation::Cut, Some(target)) => {
                bounded_extent(kernel, &def.extent, target, plane.origin_m, direction)?
            }
            _ => def.extent.clone(),
        };
        let ForwardExtrude {
            extent,
            direction,
            shift_m,
        } = extent.forward(direction);
        solved.placement = Some(plane.moved(shift_m));
        let wire = kernel.make_wire_from_sketch(&solved)?;

        let body = match def.operation {
            ExtrudeOperation::NewBody => {
                kernel.extrude(wire, extent, ExtrudeOperation::NewBody, None, direction)?
            }
            ExtrudeOperation::Cut => {
                let Some(target) = target_body else {
                    return Err(OpenCadError::validation(
                        "cut extrude requires target_feature",
                    ));
                };
                kernel.extrude(wire, extent, ExtrudeOperation::Cut, Some(target), direction)?
            }
            ExtrudeOperation::Join => {
                let new_body =
                    kernel.extrude(wire, extent, ExtrudeOperation::NewBody, None, direction)?;
                let Some(target) = target_body else {
                    return Err(OpenCadError::validation(
                        "join extrude requires target_feature",
                    ));
                };
                kernel.boolean(target, new_body, BooleanOp::Union)?
            }
        };

        Ok(FeatureOutput {
            sketch: None,
            body: Some(body),
            datum: None,
        })
    }
}

impl ExtrudeFeature {
    pub fn boss(
        sketch_feature: impl Into<String>,
        profile_ref: impl Into<String>,
        extent: ExtrudeExtent,
    ) -> Self {
        Self {
            sketch_feature: sketch_feature.into(),
            profile_ref: profile_ref.into(),
            extent,
            operation: ExtrudeOperation::NewBody,
            length_expr: None,
            target_feature: None,
        }
    }

    pub fn join(
        sketch_feature: impl Into<String>,
        profile_ref: impl Into<String>,
        target_feature: impl Into<String>,
        extent: ExtrudeExtent,
    ) -> Self {
        Self {
            sketch_feature: sketch_feature.into(),
            profile_ref: profile_ref.into(),
            extent,
            operation: ExtrudeOperation::Join,
            length_expr: None,
            target_feature: Some(target_feature.into()),
        }
    }
}
