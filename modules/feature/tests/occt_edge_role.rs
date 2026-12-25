//! MCAD-P17-023/024: edge references round or cut the edge their role names
//! (integration test: requires OCCT).
//!
//! The bottom edge below has the same direction and length, so volume alone
//! cannot tell them apart. These tests also measure the first moment.

use opencad_core::{Length, TopoRefId};
use opencad_feature::{
    bracket_semantic_refs, bracket_with_hole, ChamferFeature, FeatureDefinition, FeatureNode,
    FeatureRegistry, FilletFeature,
};
use opencad_geometry::{
    BooleanOp, ExtrudeExtent, ExtrudeOperation, FilletEdgeSelector, GeometryKernel, KernelBody,
    MassProperties, SketchPlacement, SolvedCircle, SolvedSketch, TopoRef,
};
use opencad_graph::bracket_parameters;
use opencad_kernel_occt::OcctGeometryKernel;

const SIZE_M: f64 = 0.001;
/// Bracket plate: 80 x 60 x 6 mm with its corner at the origin.
const PLATE_M: [f64; 3] = [0.080, 0.060, 0.006];

fn bracket(edge: Option<(&str, bool)>) -> MassProperties {
    let kernel = OcctGeometryKernel::new();
    let mut model = bracket_with_hole().expect("bracket");
    let mut refs = bracket_semantic_refs();
    if let Some((role, chamfer)) = edge {
        refs.push(TopoRef::edge(
            TopoRefId::new("ref:edge:under_test").expect("id"),
            "feature:extrude_base",
            role,
        ));
        let size = Length::from_meters(SIZE_M);
        let (target, reference) = ("feature:hole_mount", "ref:edge:under_test");
        let definition = if chamfer {
            FeatureDefinition::Chamfer(ChamferFeature::on_edge_ref(target, reference, size, None))
        } else {
            FeatureDefinition::Fillet(FilletFeature::on_edge_ref(target, reference, size, None))
        };
        model
            .add_node(FeatureNode::new("feature:edge", "Edge", definition))
            .expect("node");
        model
            .add_dependency("feature:hole_mount", "feature:edge")
            .expect("dependency");
    }
    model
        .regenerate(
            &kernel,
            &FeatureRegistry::with_defaults(),
            Some(&bracket_parameters()),
            Some(&refs),
        )
        .unwrap_or_else(|error| panic!("{edge:?}: {error}"));
    kernel
        .mass_properties(model.active_body().expect("body"), 1.0)
        .expect("mass")
}

#[test]
fn top_edge_roles_remove_material_from_that_top_edge() {
    let before = bracket(None);
    let quarter = std::f64::consts::FRAC_PI_4;
    // Removed section area, and its centroid distance from both faces.
    let round = (
        (1.0 - quarter) * SIZE_M.powi(2),
        SIZE_M * (5.0 / 6.0 - quarter) / (1.0 - quarter),
    );
    let cut = (0.5 * SIZE_M.powi(2), SIZE_M / 3.0);
    for (chamfer, (area, inset)) in [(false, round), (true, cut)] {
        for (role, axis, positive) in [
            ("top@+x", 0, true),
            ("top@-x", 0, false),
            ("top@+y", 1, true),
            ("top@-y", 1, false),
        ] {
            let after = bracket(Some((role, chamfer)));
            let removed = before.volume_m3 - after.volume_m3;
            let expected = area * PLATE_M[1 - axis];
            assert!(
                (removed - expected).abs() < expected * 1e-6,
                "{role} chamfer={chamfer}: removed {removed} m^3, expected {expected} m^3"
            );
            let mut center = [PLATE_M[0] / 2.0, PLATE_M[1] / 2.0, PLATE_M[2] - inset];
            center[axis] = if positive {
                PLATE_M[axis] - inset
            } else {
                inset
            };
            for (i, wanted) in center.into_iter().enumerate() {
                let actual = (before.volume_m3 * before.center_of_mass[i]
                    - after.volume_m3 * after.center_of_mass[i])
                    / removed;
                assert!(
                    (actual - wanted).abs() < 1e-6,
                    "{role} chamfer={chamfer}: material left at {actual} m, expected {wanted} m on axis {i}"
                );
            }
        }
    }
}

#[test]
fn vertical_corner_roles_remove_material_from_that_corner() {
    let before = bracket(None);
    let quarter = std::f64::consts::FRAC_PI_4;
    let round = (
        (1.0 - quarter) * SIZE_M.powi(2),
        SIZE_M * (5.0 / 6.0 - quarter) / (1.0 - quarter),
    );
    let cut = (0.5 * SIZE_M.powi(2), SIZE_M / 3.0);
    for (chamfer, (area, inset)) in [(false, round), (true, cut)] {
        for (role, x, y) in [
            ("+x@+y", true, true),
            ("-x@+y", false, true),
            ("+x@-y", true, false),
            ("-x@-y", false, false),
        ] {
            let after = bracket(Some((role, chamfer)));
            let removed = before.volume_m3 - after.volume_m3;
            let expected = area * PLATE_M[2];
            assert!(
                (removed - expected).abs() < expected * 1e-6,
                "{role} chamfer={chamfer}: removed {removed} m^3, expected {expected} m^3"
            );
            let place = |high: bool, size: f64| if high { size - inset } else { inset };
            let center = [place(x, PLATE_M[0]), place(y, PLATE_M[1]), PLATE_M[2] / 2.0];
            for (i, wanted) in center.into_iter().enumerate() {
                let actual = (before.volume_m3 * before.center_of_mass[i]
                    - after.volume_m3 * after.center_of_mass[i])
                    / removed;
                assert!(
                    (actual - wanted).abs() < 1e-6,
                    "{role} chamfer={chamfer}: {actual} m, expected {wanted} m on axis {i}"
                );
            }
        }
    }
}

fn prism(kernel: &OcctGeometryKernel, points: &[[f64; 2]], z: f64, height: f64) -> KernelBody {
    let wire = kernel
        .make_wire_from_sketch(&SolvedSketch {
            profile_ref: "outline".into(),
            points: points.to_vec(),
            closed: true,
            circle: None,
            ellipse: None,
            cubic_bezier: None,
            segments: Vec::new(),
            placement: Some(SketchPlacement {
                origin_m: [0.0, 0.0, z],
                ..SketchPlacement::global_xy()
            }),
        })
        .expect("wire");
    let extent = ExtrudeExtent::Distance {
        length: Length::from_meters(height),
    };
    kernel
        .extrude(
            wire,
            extent,
            ExtrudeOperation::NewBody,
            None,
            [0.0, 0.0, 1.0],
        )
        .expect("prism")
}

fn vertical_roles(kernel: &OcctGeometryKernel, body: &KernelBody) -> Vec<String> {
    let mut roles: Vec<String> = kernel
        .discover_body_edges(body)
        .expect("edges")
        .into_iter()
        .map(|edge| edge.role)
        .filter(|role| !role.starts_with("top@"))
        .collect();
    roles.sort();
    roles
}

/// An inner corner is not an outer corner, and a slot through a corner leaves
/// two edges that the role cannot tell apart.
#[test]
fn a_missing_or_split_corner_is_refused() {
    let kernel = OcctGeometryKernel::new();
    let refuses = |body: &KernelBody, role: &str| {
        let selector = FilletEdgeSelector::EdgeRole { role: role.into() };
        let result = kernel.fillet_edges(body.clone(), SIZE_M, selector);
        result.is_err_and(|error| error.to_string().contains("matched no edges"))
    };
    let l_shape = [
        [0.0, 0.0],
        [0.040, 0.0],
        [0.040, 0.015],
        [0.020, 0.015],
        [0.020, 0.030],
        [0.0, 0.030],
    ];
    let body = prism(&kernel, &l_shape, 0.0, 0.010);
    assert_eq!(vertical_roles(&kernel, &body), ["+x@-y", "-x@+y", "-x@-y"]);
    assert!(refuses(&body, "+x@+y"));
    assert!(!refuses(&body, "+x@-y"));

    let square = |low: f64, high: f64| [[low, low], [high, low], [high, high], [low, high]];
    let block = prism(&kernel, &square(0.0, 0.030), 0.0, 0.010);
    let slot = prism(&kernel, &square(0.025, 0.035), 0.004, 0.002);
    let split = kernel
        .boolean(block, slot, BooleanOp::Subtract)
        .expect("slotted block");
    assert_eq!(
        vertical_roles(&kernel, &split),
        ["+x@+y", "+x@+y", "+x@-y", "-x@+y", "-x@-y"]
    );
    assert!(refuses(&split, "+x@+y"));
    assert!(!refuses(&split, "-x@-y"));
    assert!(refuses(&split, "+x"));
}

/// A cylinder's top rim is one closed edge without a direction, so no
/// `top@...` role may pick it, and the bottom rim is not a substitute.
#[test]
fn a_closed_top_edge_has_no_directional_role() {
    let kernel = OcctGeometryKernel::new();
    let wire = kernel
        .make_wire_from_sketch(&SolvedSketch {
            circle: Some(SolvedCircle {
                center_m: [0.0, 0.0],
                radius_m: 0.010,
            }),
            profile_ref: "rim".into(),
            points: Vec::new(),
            closed: true,
            ellipse: None,
            cubic_bezier: None,
            segments: Vec::new(),
            placement: Some(SketchPlacement::global_xy()),
        })
        .expect("wire");
    let body = kernel
        .extrude(
            wire,
            ExtrudeExtent::Distance {
                length: Length::from_meters(0.005),
            },
            ExtrudeOperation::NewBody,
            None,
            [0.0, 0.0, 1.0],
        )
        .expect("cylinder");
    for role in ["top@+x", "top@-x", "top@+y", "top@-y"] {
        let selector = FilletEdgeSelector::EdgeRole { role: role.into() };
        let error = kernel
            .fillet_edges(body.clone(), SIZE_M, selector)
            .expect_err(role);
        assert!(error.to_string().contains("matched no edges"), "{error}");
    }
}
