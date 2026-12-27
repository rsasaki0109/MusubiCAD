//! ADR-128: extrusions that are joined to or cut from the current body.
use crate::edge_creation::regenerated;
use crate::loft_creation::LoftMode;
use crate::loft_shape::placement;
use crate::predicted_solid::{verified_combination, Predicted, Request, VerifiedSolid};
use opencad_core::{Length, OpenCadError, Result};
use opencad_feature::{
    profile_to_solved, through_all_length, uses_face_local_workplane, ExtrudeFeature,
    FeatureDefinition,
};
use opencad_file::OcadDocument;
use opencad_geometry::{
    ExtrudeExtent, ExtrudeOperation, ForwardExtrude, GeometryKernel, ProfileSegment,
    SketchPlacement, SolvedSketch, SweepShape,
};
use opencad_sketch::workplane::Workplane;

/// Allowed difference in volume, relative to the predicted volume.
const SHAPE_TOLERANCE: f64 = 1e-6;

fn invalid(message: &str) -> OpenCadError {
    OpenCadError::validation(format!("extrude creation: {message}"))
}

/// Exact volume and first moment of the outline moved straight along
/// `direction`, a unit vector square to `plane`.
fn predict(
    outline: &SolvedSketch,
    plane: SketchPlacement,
    direction: [f64; 3],
    length_m: f64,
) -> Result<Predicted> {
    let (volume, moment) = if let Some(ellipse) = outline.ellipse {
        let volume =
            std::f64::consts::PI * ellipse.major_radius_m * ellipse.minor_radius_m * length_m;
        let center = plane.map_point(ellipse.center_m[0], ellipse.center_m[1]);
        let middle = |i: usize| center[i] + direction[i] * length_m / 2.;
        (volume, std::array::from_fn(|i| middle(i) * volume))
    } else {
        // An extrusion is a sweep along a straight path.
        let path = SolvedSketch {
            profile_ref: String::new(),
            points: vec![[0., 0.], [length_m, 0.]],
            closed: false,
            circle: None,
            ellipse: None,
            cubic_bezier: None,
            segments: vec![ProfileSegment::Line {
                start_m: [0., 0.],
                end_m: [length_m, 0.],
            }],
            placement: Some(SketchPlacement {
                origin_m: plane.origin_m,
                x_axis_m: direction,
                y_axis_m: plane.x_axis_m,
            }),
        };
        SweepShape::new(outline, &path)?.volume_and_moment()?
    };
    Ok(Predicted {
        volume,
        moment,
        slack: volume * SHAPE_TOLERANCE,
    })
}

/// Join or cut the admitted new-body extrusion `boss`.
/// Also returns the ID and name of the body's feature.
pub(crate) fn combine<K: GeometryKernel>(
    doc: &OcadDocument,
    kernel: &K,
    (id, name): (&str, &str),
    mode: LoftMode,
    boss: &ExtrudeFeature,
) -> Result<((String, String), VerifiedSolid)> {
    let model = regenerated(doc, kernel)?;
    let (target, target_body) = crate::edge_creation::current_body(doc, &model)
        .ok_or_else(|| invalid("the part has no body yet; make a new body first"))?;
    let target_name = model
        .nodes
        .get(&target)
        .map_or_else(|| target.clone(), |node| node.name.clone());
    let sketch = match model.nodes.get(&boss.sketch_feature).map(|n| &n.definition) {
        Some(FeatureDefinition::Sketch(owner)) => model.sketches.get(&owner.sketch_id),
        _ => None,
    }
    .ok_or_else(|| invalid("missing sketch"))?;
    let mut plane = placement(&model, &sketch.workplane)
        .ok_or_else(|| invalid("join and cut need a sketch on a global, custom or datum plane"))?;
    let mut flat = sketch.clone();
    flat.workplane = Workplane::xy();
    let mut outline = SolvedSketch {
        placement: Some(plane),
        ..profile_to_solved(&flat, &boss.profile_ref)?
    };
    if outline.cubic_bezier.is_some() {
        return Err(invalid("closed cubic outlines can only make a new body"));
    }
    let mut direction = plane.extrude_direction_m();
    if mode == LoftMode::Cut && uses_face_local_workplane(sketch) {
        direction = direction.map(|d| -d);
    }
    let ForwardExtrude {
        extent,
        direction,
        shift_m,
    } = boss.extent.forward(direction);
    plane = plane.moved(shift_m);
    let length = match extent {
        ExtrudeExtent::Distance { length } => length,
        // Both sides are one extrusion of twice the length from its far end.
        ExtrudeExtent::Symmetric { length } => {
            plane = plane.moved(direction.map(|d| -d * length.meters()));
            Length::from_meters(length.meters() * 2.)
        }
        ExtrudeExtent::ThroughAll => {
            through_all_length(kernel, &target_body, plane.origin_m, direction)?
        }
        _ => return Err(ExtrudeExtent::not_forward()),
    };
    outline.placement = Some(plane);
    let predicted = [predict(&outline, plane, direction, length.meters())?];
    // A cut can run against the plane's normal, unlike a new body, so the
    // extrusion alone is built here and not from a trial feature.
    let own = kernel.extrude(
        kernel.make_wire_from_sketch(&outline)?,
        ExtrudeExtent::Distance { length },
        ExtrudeOperation::NewBody,
        None,
        direction,
    )?;
    let solid = verified_combination(
        doc,
        &model,
        kernel,
        &Request {
            noun: "extrude",
            id,
            name,
            mode,
            predicted: &predicted,
        },
        own,
        |operation, target_feature| {
            FeatureDefinition::Extrude(ExtrudeFeature {
                operation,
                target_feature,
                ..boss.clone()
            })
        },
    )
    .map_err(|error| {
        if mode == LoftMode::Cut && error.to_string().contains("would not change the body") {
            invalid(
                "the cut would not change the body; a cut runs into the part from a datum plane, and along the plane's direction from XY, XZ or YZ, unless it is reversed",
            )
        } else {
            error
        }
    })?;
    Ok(((target, target_name), solid))
}
