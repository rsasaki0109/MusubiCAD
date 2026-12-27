//! Effects a patch promises, checked on the changed document.

use opencad_ai::ExpectedEffect;
use opencad_core::{OpenCadError, Result};
use opencad_file::OcadDocument;
use serde::{Deserialize, Serialize};

/// Significant digits kept for reported volumes and masses.
///
/// OCCT's mass integration over curved faces differs between platforms in
/// the last bits (about 1e-16 relative), which made byte-compared review
/// artifacts platform dependent.  Twelve significant digits keep sub-nm^3
/// resolution for parts up to cubic metres while staying reproducible.
const REPORTED_SIGNIFICANT_DIGITS: i32 = 12;

/// Result of checking one declared expected effect.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EffectCheck {
    pub effect: ExpectedEffect,
    pub passed: bool,
    pub message: String,
}

/// Round `value` to [`REPORTED_SIGNIFICANT_DIGITS`] significant digits.
pub fn round_significant(value: f64) -> f64 {
    if value == 0.0 || !value.is_finite() {
        return value;
    }
    let exponent = value.abs().log10().floor() as i32;
    let scale = 10f64.powi(REPORTED_SIGNIFICANT_DIGITS - 1 - exponent);
    (value * scale).round() / scale
}

/// Check every effect. `mass_delta_kg` is absent when a mass is unknown.
pub fn check_expected_effects(
    effects: &[ExpectedEffect],
    before: &OcadDocument,
    after: &OcadDocument,
    mass_delta_kg: Option<f64>,
    after_interference_count: Option<usize>,
) -> Vec<EffectCheck> {
    effects
        .iter()
        .cloned()
        .map(|effect| {
            let (passed, message) = match &effect {
                ExpectedEffect::SketchPointPosition { sketch_id, point_id, position_m, tolerance_m } => {
                    let measured=(|| -> Result<[f64;2]> {
                        if !tolerance_m.is_finite() || *tolerance_m<=0. || position_m.iter().any(|v| !v.is_finite()) { return Err(OpenCadError::validation("invalid sketch point expected effect")); }
                        let sketch=after.sketches.iter().find(|s|s.id.as_str()==sketch_id).ok_or_else(||OpenCadError::not_found("expected sketch"))?;
                        let values=opencad_graph::evaluate_param_graph(&after.parameters)?;
                        let solved=opencad_feature::param_apply::solved_sketch_copy(sketch,&values)?;
                        let Some(opencad_sketch::SketchEntity::Point(point))=solved.find_entity(point_id) else { return Err(OpenCadError::not_found("expected solved point")); };
                        let (opencad_sketch::Coord::Literal(x),opencad_sketch::Coord::Literal(y))=(&point.x,&point.y) else { return Err(OpenCadError::validation("expected point coordinates unresolved")); };
                        Ok([*x,*y])
                    })();
                    match measured { Ok(p)=> {let gap=(p[0]-position_m[0]).hypot(p[1]-position_m[1]);(gap<=*tolerance_m,format!("solved point {sketch_id}/{point_id} gap {gap} m (limit {tolerance_m} m)"))},Err(e)=>(false,e.to_string()) }
                },
                ExpectedEffect::ParameterExprEquals { id, expr } => {
                    let actual = after.parameters.get(id).map(|entry| entry.expr.as_str());
                    (
                        actual == Some(expr.as_str()),
                        format!(
                            "parameter '{id}' expression is {}",
                            actual.unwrap_or("<missing>")
                        ),
                    )
                }
                ExpectedEffect::MassDeltaKg { min, max } => {
                    let delta = mass_delta_kg.map(round_significant);
                    (
                        delta.is_some_and(|value| value >= *min && value <= *max),
                        format!(
                            "mass delta is {} kg",
                            delta.map_or("unavailable".into(), |value| value.to_string())
                        ),
                    )
                }
                ExpectedEffect::DrawingChanged { expected } => {
                    let changed = before.drawing != after.drawing;
                    (changed == *expected, format!("drawing changed: {changed}"))
                }
                ExpectedEffect::NoAssemblyInterference => match after_interference_count {
                    Some(count) => (
                        count == 0,
                        format!("assembly interference count is {count}"),
                    ),
                    None => (false, "document is not an assembly".into()),
                },
            };
            EffectCheck {
                effect,
                passed,
                message,
            }
        })
        .collect()
}

/// Number of declared expected effects that did not pass review.
/// An expected effect in words.
pub fn expected_effect_label(effect: &ExpectedEffect) -> String {
    match effect {
        ExpectedEffect::SketchPointPosition {
            sketch_id,
            point_id,
            ..
        } => format!("Solved point {sketch_id}/{point_id}"),
        ExpectedEffect::ParameterExprEquals { id, expr } => {
            format!("Parameter {id} equals {expr}")
        }
        ExpectedEffect::MassDeltaKg { min, max } => {
            format!("Mass delta is between {min} kg and {max} kg")
        }
        ExpectedEffect::DrawingChanged { expected } => {
            format!("Drawing changed is {expected}")
        }
        ExpectedEffect::NoAssemblyInterference => "No assembly interference".into(),
    }
}
