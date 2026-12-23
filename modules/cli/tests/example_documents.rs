//! Committed example documents regenerate with OCCT.

use opencad_feature::FeatureRegistry;
use opencad_file::{read_expanded_dir, validate_expanded_dir};
use opencad_geometry::GeometryKernel;
use opencad_kernel_occt::OcctGeometryKernel;

fn workspace_root() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .expect("workspace root")
        .to_path_buf()
}

#[test]
fn example_robot_arm_assembly_regenerates_with_occt() {
    use opencad_assembly::{detect_interferences, regenerate_assembly, ChildPart, ResolvedChild};

    let root = workspace_root().join("examples/robot_arm_assembly.ocad.d");
    validate_expanded_dir(&root).expect("validate");
    let doc = read_expanded_dir(&root).expect("read");
    let assembly = doc.assembly.clone().expect("assembly");

    let kernel = OcctGeometryKernel::new();
    let registry = FeatureRegistry::with_defaults();
    let assembly_id = opencad_core::DocumentId::new("doc:robot_arm_assembly_001").expect("id");

    let mut loader = |child_path: &std::path::Path| {
        let child = read_expanded_dir(child_path).expect("read child");
        let doc_id = child.metadata.id.clone();
        let parameters = child.parameters.clone();
        let part = child.into_part_model();
        Ok(ResolvedChild::Part(Box::new(ChildPart {
            doc_id,
            parameters,
            part,
            semantic_refs: Vec::new(),
        })))
    };
    let report = regenerate_assembly(
        &assembly,
        &assembly_id,
        &root,
        &kernel,
        &registry,
        &mut loader,
    )
    .expect("regen");

    assert_eq!(report.instance_count, 4);
    assert_eq!(report.successful_instances, 4);
    let mass = report.scene.mass.expect("mass");
    assert!(mass.mass_kg > 0.1, "robot arm mass {} kg", mass.mass_kg);
    let solve = report.mate_solve.expect("mate solve report");
    assert!(
        solve.max_error < 1e-6,
        "mate solve max error {}",
        solve.max_error
    );

    // Stacked links must not interfere; the exact common-volume computation
    // must also not fail on touching or disjoint joint hubs.
    let interferences = detect_interferences(&kernel, &report.scene, 1e-12).expect("interferences");
    assert!(
        interferences.is_empty(),
        "robot arm should have zero interference: {interferences:?}"
    );
}

/// Joint motion sweeps (MCAD-P10-002) agree with a brute-force check: the
/// planar arm clears itself through every joint range, and the six-axis
/// arm's worst sampled pose has exactly the pairs a full re-pose finds.
#[test]
fn example_arm_motion_sweeps_match_a_full_repose() {
    use std::collections::BTreeMap;

    use opencad_assembly::{
        detect_interferences_with_tolerance, kinematic_tree, regenerate_assembly,
        sample_motion_interference, solve_assembly_mates, AssemblyInterferenceTolerance,
        AssemblyScene, ChildPart, InstanceRegenResult, ResolvedChild,
    };

    let kernel = OcctGeometryKernel::new();
    let registry = FeatureRegistry::with_defaults();
    let regenerate = |name: &str, id: &str| {
        let root = workspace_root().join("examples").join(name);
        let assembly = read_expanded_dir(&root)
            .expect("read")
            .assembly
            .expect("assembly");
        let mut loader = |child_path: &std::path::Path| {
            let child = read_expanded_dir(child_path).expect("read child");
            Ok(ResolvedChild::Part(Box::new(ChildPart {
                doc_id: child.metadata.id.clone(),
                parameters: child.parameters.clone(),
                part: child.into_part_model(),
                semantic_refs: Vec::new(),
            })))
        };
        let report = regenerate_assembly(
            &assembly,
            &opencad_core::DocumentId::new(id).expect("id"),
            &root,
            &kernel,
            &registry,
            &mut loader,
        )
        .expect("regen");
        (assembly, report.scene)
    };
    let tolerance = AssemblyInterferenceTolerance::default();

    let (planar, planar_scene) =
        regenerate("robot_arm_assembly.ocad.d", "doc:robot_arm_assembly_001");
    let sweep = sample_motion_interference(&kernel, &planar, &planar_scene, 9, tolerance)
        .expect("planar sweep");
    assert_eq!((sweep.joints, sweep.poses_checked), (3, 27));
    assert_eq!(sweep.max_count, 0, "{sweep:?}");
    assert!(sweep.worst.is_none());

    let (mut arm, arm_scene) = regenerate("six_axis_arm.ocad.d", "doc:six_axis_arm_001");
    let clear =
        sample_motion_interference(&kernel, &arm, &arm_scene, 13, tolerance).expect("clear sweep");
    assert_eq!((clear.joints, clear.poses_checked), (6, 78));
    assert_eq!(clear.max_count, 0, "{clear:?}");
    assert!(clear.worst.is_none());

    // Restore the historical unsafe elbow limit in memory to retain the
    // collision/optimized-vs-brute-force regression after fixing the example.
    let elbow = arm
        .joints
        .iter_mut()
        .find(|joint| joint.id.as_str() == "joint:elbow")
        .expect("elbow");
    if let opencad_assembly::JointMotion::Revolute { upper_rad, .. } = &mut elbow.motion {
        *upper_rad = 100.0_f64.to_radians();
    } else {
        panic!("elbow must be revolute");
    }
    let sweep =
        sample_motion_interference(&kernel, &arm, &arm_scene, 13, tolerance).expect("arm sweep");
    assert_eq!((sweep.joints, sweep.poses_checked), (6, 78));
    assert_eq!(sweep.rest_count, 0);
    let worst = sweep
        .worst
        .clone()
        .expect("the elbow folds the hand into the base");
    assert_eq!(worst.pose.joint_instance, "instance:forearm");
    assert_eq!(worst.pairs.len(), sweep.max_count);
    let repeated =
        sample_motion_interference(&kernel, &arm, &arm_scene, 13, tolerance).expect("repeat");
    assert_eq!(repeated, sweep, "sweeps are deterministic");

    // Re-pose every instance at the worst pose and check all pairs.
    let (instances, _) = solve_assembly_mates(&arm).expect("solve");
    let mut solved = arm.clone();
    solved.instances = instances;
    let placements: BTreeMap<_, _> = solved
        .instances
        .iter()
        .map(|instance| {
            (
                instance.id.as_str().to_string(),
                instance.placement.transform,
            )
        })
        .collect();
    let posed = kinematic_tree(&solved)
        .expect("tree")
        .pose(&BTreeMap::from([(
            worst.pose.joint_instance.clone(),
            worst.pose.position,
        )]))
        .expect("pose");
    let posed: BTreeMap<_, _> = posed
        .into_iter()
        .map(|(instance, world)| (instance.as_str().to_string(), world))
        .collect();
    let scene = AssemblyScene {
        leaves: Vec::new(),
        articulated: false,
        context_dof: None,

        instances: arm_scene
            .instances
            .iter()
            .map(|instance| {
                let body = instance.body.clone().expect("body");
                let world = posed[instance.instance_id.as_str()];
                let inverse = placements[instance.instance_id.as_str()]
                    .inverse()
                    .expect("inverse");
                InstanceRegenResult {
                    instance_id: instance.instance_id.clone(),
                    status: instance.status.clone(),
                    body: Some(
                        kernel
                            .transform_body(body, world.compose(inverse))
                            .expect("transform"),
                    ),
                }
            })
            .collect(),
        compound_body: None,
        bounding_box: None,
        mass: None,
    };
    let full: Vec<[String; 2]> = detect_interferences_with_tolerance(&kernel, &scene, tolerance)
        .expect("interferences")
        .into_iter()
        .map(|hit| {
            [
                hit.first.as_str().to_string(),
                hit.second.as_str().to_string(),
            ]
        })
        .collect();
    assert_eq!(full, worst.pairs);
}

#[test]
fn example_six_axis_arm_regenerates_with_occt_without_interference() {
    use opencad_assembly::{
        detect_interferences, kinematic_tree, regenerate_assembly, six_axis_arm_model, ChildPart,
        ResolvedChild,
    };

    let root = workspace_root().join("examples/six_axis_arm.ocad.d");
    validate_expanded_dir(&root).expect("validate");
    let doc = read_expanded_dir(&root).expect("read");
    let assembly = doc.assembly.clone().expect("assembly");
    // The committed example is the generator's model; placements match to
    // within the last bit the JSON writer keeps.
    let model = six_axis_arm_model().expect("model");
    assert_eq!(assembly.joints, model.joints);
    assert_eq!(assembly.connectors.len(), model.connectors.len());
    for (stored, built) in assembly.instances.iter().zip(&model.instances) {
        assert_eq!(stored.id, built.id);
        let (a, b) = (stored.placement.transform, built.placement.transform);
        assert!(opencad_geometry::RigidTransform::points_near(
            a.translation_m,
            b.translation_m,
            1e-12
        ));
        assert!(opencad_geometry::RigidTransform::matrices_near(
            &a.rotation,
            &b.rotation,
            1e-12
        ));
    }
    assert_eq!(kinematic_tree(&assembly).expect("tree").links.len(), 7);

    let kernel = OcctGeometryKernel::new();
    let registry = FeatureRegistry::with_defaults();
    let assembly_id = opencad_core::DocumentId::new("doc:six_axis_arm_001").expect("id");
    let mut loader = |child_path: &std::path::Path| {
        let child = read_expanded_dir(child_path).expect("read child");
        let doc_id = child.metadata.id.clone();
        let parameters = child.parameters.clone();
        let part = child.into_part_model();
        Ok(ResolvedChild::Part(Box::new(ChildPart {
            doc_id,
            parameters,
            part,
            semantic_refs: Vec::new(),
        })))
    };
    let report = regenerate_assembly(
        &assembly,
        &assembly_id,
        &root,
        &kernel,
        &registry,
        &mut loader,
    )
    .expect("regen");
    assert_eq!(report.successful_instances, 7);
    let solve = report.mate_solve.expect("mate solve report");
    assert!(
        solve.max_error < 1e-6,
        "mate solve max error {}",
        solve.max_error
    );
    // Links meet face to face or tangent; none overlap at the zero pose.
    let interferences = detect_interferences(&kernel, &report.scene, 1e-12).expect("interferences");
    assert!(
        interferences.is_empty(),
        "six-axis arm should have zero interference: {interferences:?}"
    );
}

#[test]
fn example_robot_arm_assembly_preview_renders_png() {
    use opencad_desktop::load_view_data;

    let root = workspace_root().join("examples/robot_arm_assembly.ocad.d");
    let data = load_view_data(root.to_str().expect("path")).expect("view data");
    assert!(
        data.scene.triangle_count() > 0,
        "assembly scene has no triangles"
    );
    assert!(!data.scene.meshes.is_empty());
    let bounds = data.scene.bounds;
    assert!(bounds.max[1] - bounds.min[1] > 0.1);
}

#[test]
fn example_bearing_carrier_regenerates_with_occt() {
    let path = workspace_root().join("examples/bearing_carrier.ocad.d");
    validate_expanded_dir(&path).expect("validate");
    let doc = read_expanded_dir(&path).expect("read");
    let parameters = doc.parameters.clone();
    let mut model = doc.into_part_model();
    let kernel = OcctGeometryKernel::new();
    let registry = FeatureRegistry::with_defaults();
    let report = model
        .regenerate(&kernel, &registry, Some(&parameters), None)
        .expect("regen");
    let body = model.active_body().expect("body");
    let mass = kernel.mass_properties(body, 2700.0).expect("mass");

    assert_eq!(report.regenerated.len(), 9);
    assert!(model.outputs.contains_key("feature:bearing_bore"));
    assert!(model.outputs.contains_key("feature:bolt_circle"));
    // The 96 x 72 mm plate keeps its rectangle (MCAD-P7-014); it used to
    // skew toward the 80 x 60 mm sketch coordinates and weigh 0.131 kg.
    assert!(
        (0.15..=0.16).contains(&mass.mass_kg),
        "bearing carrier mass {} kg",
        mass.mass_kg
    );
    let bounds = kernel.bounding_box(body).expect("bounds");
    for (axis, extent) in [(0, 0.096), (1, 0.072)] {
        let size = bounds.max[axis] - bounds.min[axis];
        assert!((size - extent).abs() < 1e-6, "axis {axis}: {size} m");
    }
}

#[test]
fn example_robot_joint_actuator_regenerates_with_occt() {
    let path = workspace_root().join("examples/robot_joint_actuator.ocad.d");
    validate_expanded_dir(&path).expect("validate");
    let doc = read_expanded_dir(&path).expect("read");
    let parameters = doc.parameters.clone();
    let mut model = doc.into_part_model();
    let kernel = OcctGeometryKernel::new();
    let registry = FeatureRegistry::with_defaults();
    let report = model
        .regenerate(&kernel, &registry, Some(&parameters), None)
        .expect("regen");
    let body = model.active_body().expect("body");
    let mass = kernel.mass_properties(body, 2700.0).expect("mass");

    assert_eq!(report.regenerated.len(), 22);
    assert!(model.outputs.contains_key("feature:pcd_fasteners"));
    assert!(model.outputs.contains_key("feature:radial_ribs"));
    assert!(model.outputs.contains_key("feature:mounting_holes"));
    assert!((0.60..=0.62).contains(&mass.mass_kg));
}

#[test]
fn example_robot_joint_actuator_plate_and_ears_resize_without_skewing() {
    let path = workspace_root().join("examples/robot_joint_actuator.ocad.d");
    let measure = |edits: &[(&str, &str)]| {
        let doc = read_expanded_dir(&path).expect("read");
        let mut parameters = doc.parameters.clone();
        for (id, expr) in edits {
            parameters.set_expr(id, *expr).expect("set");
        }
        let mut model = doc.into_part_model();
        let kernel = OcctGeometryKernel::new();
        model
            .regenerate(
                &kernel,
                &FeatureRegistry::with_defaults(),
                Some(&parameters),
                None,
            )
            .expect("regen");
        let body = model.active_body().expect("body");
        let volume_mm3 = kernel.mass_properties(body, 1.0).expect("mass").volume_m3 * 1e9;
        let bounds = kernel.bounding_box(body).expect("bounds");
        (volume_mm3, bounds)
    };

    // The plate is 10 mm thick and the hub axis sits at (70, 55) mm. Each ear
    // is 16 mm tall and overlaps the plate edge by 3 mm, whatever the width.
    let (before, _) = measure(&[]);
    for (edits, added_mm3, x_mm, y_mm) in [
        (
            &[("param:width", "180 mm")][..],
            40.0 * 110.0 * 10.0,
            [-39.0, 179.0],
            [0.0, 110.0],
        ),
        (
            &[("param:height", "150 mm")][..],
            140.0 * 40.0 * 10.0,
            [-19.0, 159.0],
            [-20.0, 130.0],
        ),
        (
            &[("param:mounting_ear_width", "30 mm")][..],
            2.0 * 8.0 * 34.0 * 16.0,
            [-27.0, 167.0],
            [0.0, 110.0],
        ),
        (
            // Beside the plate the ear is 16 mm tall; over it only the top
            // 6 mm is new material.
            &[("param:mounting_ear_depth", "50 mm")][..],
            2.0 * 16.0 * (19.0 * 16.0 + 3.0 * 6.0),
            [-19.0, 159.0],
            [0.0, 110.0],
        ),
    ] {
        let (after, bounds) = measure(edits);
        assert!(
            (after - before - added_mm3).abs() < 1.0,
            "{edits:?}: added {} mm3, expected {added_mm3} mm3",
            after - before
        );
        for (axis, [low, high]) in [(0, x_mm), (1, y_mm)] {
            assert!(
                (bounds.min[axis] * 1000.0 - low).abs() < 1e-2
                    && (bounds.max[axis] * 1000.0 - high).abs() < 1e-2,
                "{edits:?}: axis {axis} spans {:?}..{:?} m",
                bounds.min[axis],
                bounds.max[axis]
            );
        }
    }
}

#[test]
fn example_revolves_keep_their_radii_when_the_height_changes() {
    // Volume alone cannot catch a shifted profile: the difference of the
    // squared radii stays the same. The bounds show the true outer radius.
    for (name, turn) in [("revolve_bushing", 1.0), ("revolve_sector", 0.5)] {
        for height_mm in [2.0, 200.0] {
            let path = workspace_root().join(format!("examples/{name}.ocad.d"));
            let doc = read_expanded_dir(&path).expect("read");
            let mut parameters = doc.parameters.clone();
            parameters
                .set_expr("param:height", format!("{height_mm} mm"))
                .expect("height");
            let mut model = doc.into_part_model();
            let kernel = OcctGeometryKernel::new();
            model
                .regenerate(
                    &kernel,
                    &FeatureRegistry::with_defaults(),
                    Some(&parameters),
                    None,
                )
                .expect("regen");
            let body = model.active_body().expect("body");
            let volume_mm3 = kernel.mass_properties(body, 1.0).expect("mass").volume_m3 * 1e9;
            let expected_mm3 =
                std::f64::consts::PI * (25.0_f64.powi(2) - 15.0_f64.powi(2)) * height_mm * turn;
            assert!(
                (volume_mm3 / expected_mm3 - 1.0).abs() < 1e-6,
                "{name} {height_mm} mm: {volume_mm3} mm3, expected {expected_mm3} mm3"
            );
            let bounds = kernel.bounding_box(body).expect("bounds");
            for (actual, expected) in [
                (bounds.min[0], -25.0),
                (bounds.max[0], 25.0),
                (bounds.min[1], 0.0),
                (bounds.max[1], height_mm),
            ] {
                assert!(
                    (actual * 1000.0 - expected).abs() < 1e-2,
                    "{name} {height_mm} mm: bound {} mm, expected {expected} mm",
                    actual * 1000.0
                );
            }
        }
    }
}

#[test]
fn example_bracket_face_pin_regenerates_with_occt() {
    let path = workspace_root().join("examples/bracket_face_pin.ocad.d");
    validate_expanded_dir(&path).expect("validate");
    let doc = read_expanded_dir(&path).expect("read");
    let params = doc.parameters.clone();
    let semantic_refs = doc.semantic_refs.clone();
    let mut model = doc.into_part_model();
    let kernel = OcctGeometryKernel::new();
    let registry = FeatureRegistry::with_defaults();
    model
        .regenerate(&kernel, &registry, Some(&params), Some(&semantic_refs))
        .expect("regen");
    let body = model.active_body().expect("body");
    let mass = kernel.mass_properties(body, 2700.0).expect("mass");
    let plate_volume = 0.08 * 0.06 * 0.006;
    assert!(
        mass.volume_m3 > plate_volume,
        "face pin example should fuse pin onto plate: {} vs {}",
        mass.volume_m3,
        plate_volume
    );
    // The pin stands on the top face: 6 mm plate plus 12 mm pin.  With the
    // old custom-workplane axes it lay on its side and reached 11 mm.
    let bounds = kernel.bounding_box(body).expect("bounds");
    assert!(
        (bounds.max[2] - 0.018).abs() < 1e-6,
        "pin top at {} m",
        bounds.max[2]
    );
}

#[test]
fn example_bracket_edge_fillet_regenerates_with_occt() {
    let path = workspace_root().join("examples/bracket_edge_fillet.ocad.d");
    validate_expanded_dir(&path).expect("validate");
    let doc = read_expanded_dir(&path).expect("read");
    let params = doc.parameters.clone();
    let semantic_refs = doc.semantic_refs.clone();
    let mut model = doc.into_part_model();
    let kernel = OcctGeometryKernel::new();
    let registry = FeatureRegistry::with_defaults();
    model
        .regenerate(&kernel, &registry, Some(&params), Some(&semantic_refs))
        .expect("regen");
    let body = model.active_body().expect("body");
    let mass = kernel.mass_properties(body, 2700.0).expect("mass");
    let plate_volume = 0.08 * 0.06 * 0.006;
    assert!(
        mass.volume_m3 < plate_volume,
        "edge fillet example should round one edge and reduce volume: {} vs {}",
        mass.volume_m3,
        plate_volume
    );
}

#[test]
fn example_revolve_bushing_regenerates_with_occt() {
    let path = workspace_root().join("examples/revolve_bushing.ocad.d");
    validate_expanded_dir(&path).expect("validate");
    let doc = read_expanded_dir(&path).expect("read");
    let parameters = doc.parameters.clone();
    let mut model = doc.into_part_model();
    let kernel = OcctGeometryKernel::new();
    let registry = FeatureRegistry::with_defaults();
    model
        .regenerate(&kernel, &registry, Some(&parameters), None)
        .expect("regen");
    let body = model.active_body().expect("body");
    let mass = kernel.mass_properties(body, 2700.0).expect("mass");
    let expected = std::f64::consts::PI * (0.025_f64.powi(2) - 0.015_f64.powi(2)) * 0.02;
    assert!(
        (mass.volume_m3 - expected).abs() < 1e-8,
        "revolve bushing example volume {} vs {}",
        mass.volume_m3,
        expected
    );
}

#[test]
fn example_revolve_sector_regenerates_with_occt() {
    let path = workspace_root().join("examples/revolve_sector.ocad.d");
    validate_expanded_dir(&path).expect("validate");
    let doc = read_expanded_dir(&path).expect("read");
    let parameters = doc.parameters.clone();
    let mut model = doc.into_part_model();
    let kernel = OcctGeometryKernel::new();
    let registry = FeatureRegistry::with_defaults();
    model
        .regenerate(&kernel, &registry, Some(&parameters), None)
        .expect("regen");
    let body = model.active_body().expect("body");
    let mass = kernel.mass_properties(body, 2700.0).expect("mass");
    let expected_full = std::f64::consts::PI * (0.025_f64.powi(2) - 0.015_f64.powi(2)) * 0.02;
    let expected = expected_full * 0.5;
    assert!(
        (mass.volume_m3 - expected).abs() < 1e-8,
        "revolve sector example volume {} vs {}",
        mass.volume_m3,
        expected
    );
}

#[test]
fn example_bracket_boss_join_regenerates_with_occt() {
    let path = workspace_root().join("examples/bracket_boss_join.ocad.d");
    validate_expanded_dir(&path).expect("validate");
    let doc = read_expanded_dir(&path).expect("read");
    let params = doc.parameters.clone();
    let mut model = doc.into_part_model();
    let kernel = OcctGeometryKernel::new();
    let registry = FeatureRegistry::with_defaults();
    model
        .regenerate(&kernel, &registry, Some(&params), None)
        .expect("regen");
    let body = model.active_body().expect("body");
    let mass = kernel.mass_properties(body, 2700.0).expect("mass");
    let plate_volume = 0.08 * 0.06 * 0.006;
    assert!(
        mass.volume_m3 > plate_volume,
        "boss join example should fuse boss onto plate: {} vs {}",
        mass.volume_m3,
        plate_volume
    );
}

#[test]
fn example_bracket_hole_row_regenerates_with_occt() {
    let path = workspace_root().join("examples/bracket_hole_row.ocad.d");
    validate_expanded_dir(&path).expect("validate");
    let doc = read_expanded_dir(&path).expect("read");
    let params = doc.parameters.clone();
    let semantic_refs = doc.semantic_refs.clone();
    let mut model = doc.into_part_model();
    let kernel = OcctGeometryKernel::new();
    let registry = FeatureRegistry::with_defaults();
    model
        .regenerate(
            &kernel,
            &registry,
            Some(&params),
            if semantic_refs.is_empty() {
                None
            } else {
                Some(&semantic_refs)
            },
        )
        .expect("regen");
    let body = model.active_body().expect("body");
    let mass = kernel.mass_properties(body, 2700.0).expect("mass");
    let plate_volume = 0.08 * 0.06 * 0.006;
    assert!(
        mass.volume_m3 < plate_volume,
        "hole row example should reduce plate volume: {} vs {}",
        mass.volume_m3,
        plate_volume
    );
}

#[test]
fn example_bracket_hole_ring_regenerates_with_occt() {
    let path = workspace_root().join("examples/bracket_hole_ring.ocad.d");
    validate_expanded_dir(&path).expect("validate");
    let doc = read_expanded_dir(&path).expect("read");
    let params = doc.parameters.clone();
    let semantic_refs = doc.semantic_refs.clone();
    let mut model = doc.into_part_model();
    let kernel = OcctGeometryKernel::new();
    let registry = FeatureRegistry::with_defaults();
    model
        .regenerate(
            &kernel,
            &registry,
            Some(&params),
            if semantic_refs.is_empty() {
                None
            } else {
                Some(&semantic_refs)
            },
        )
        .expect("regen");
    let body = model.active_body().expect("body");
    let mass = kernel.mass_properties(body, 2700.0).expect("mass");
    let plate_volume = 0.08 * 0.06 * 0.006;
    assert!(
        mass.volume_m3 < plate_volume,
        "hole ring example should reduce plate volume: {} vs {}",
        mass.volume_m3,
        plate_volume
    );
}

#[test]
fn example_bracket_pin_row_regenerates_with_occt() {
    let path = workspace_root().join("examples/bracket_pin_row.ocad.d");
    validate_expanded_dir(&path).expect("validate");
    let doc = read_expanded_dir(&path).expect("read");
    let params = doc.parameters.clone();
    let semantic_refs = doc.semantic_refs.clone();
    let mut model = doc.into_part_model();
    let kernel = OcctGeometryKernel::new();
    let registry = FeatureRegistry::with_defaults();
    model
        .regenerate(
            &kernel,
            &registry,
            Some(&params),
            if semantic_refs.is_empty() {
                None
            } else {
                Some(&semantic_refs)
            },
        )
        .expect("regen");
    let body = model.active_body().expect("body");
    let mass = kernel.mass_properties(body, 2700.0).expect("mass");
    let plate_volume = 0.08 * 0.06 * 0.006;
    assert!(
        mass.volume_m3 > plate_volume,
        "pin row example should fuse bosses onto plate: {} vs {}",
        mass.volume_m3,
        plate_volume
    );
}

#[test]
fn example_bracket_pin_ring_regenerates_with_occt() {
    let path = workspace_root().join("examples/bracket_pin_ring.ocad.d");
    validate_expanded_dir(&path).expect("validate");
    let doc = read_expanded_dir(&path).expect("read");
    let params = doc.parameters.clone();
    let semantic_refs = doc.semantic_refs.clone();
    let mut model = doc.into_part_model();
    let kernel = OcctGeometryKernel::new();
    let registry = FeatureRegistry::with_defaults();
    model
        .regenerate(
            &kernel,
            &registry,
            Some(&params),
            if semantic_refs.is_empty() {
                None
            } else {
                Some(&semantic_refs)
            },
        )
        .expect("regen");
    let body = model.active_body().expect("body");
    let mass = kernel.mass_properties(body, 2700.0).expect("mass");
    // Four separate Ø10 mm bosses, each rising 6 mm above the 6 mm plate:
    // copies stacked on the pattern axis would add only one boss.
    let plate_volume = 0.08 * 0.06 * 0.006;
    let boss_volume = std::f64::consts::PI * 0.005 * 0.005 * 0.006;
    let expected = plate_volume + 4.0 * boss_volume;
    assert!(
        (mass.volume_m3 - expected).abs() <= 1e-12,
        "pin ring example should fuse a ring of four bosses onto the plate: {} vs {}",
        mass.volume_m3,
        expected
    );
}

#[test]
fn example_bracket_pin_mirror_regenerates_with_occt() {
    let path = workspace_root().join("examples/bracket_pin_mirror.ocad.d");
    validate_expanded_dir(&path).expect("validate");
    let doc = read_expanded_dir(&path).expect("read");
    let params = doc.parameters.clone();
    let semantic_refs = doc.semantic_refs.clone();
    let mut model = doc.into_part_model();
    let kernel = OcctGeometryKernel::new();
    let registry = FeatureRegistry::with_defaults();
    model
        .regenerate(
            &kernel,
            &registry,
            Some(&params),
            if semantic_refs.is_empty() {
                None
            } else {
                Some(&semantic_refs)
            },
        )
        .expect("regen");
    let body = model.active_body().expect("body");
    let mass = kernel.mass_properties(body, 2700.0).expect("mass");
    let plate_volume = 0.08 * 0.06 * 0.006;
    assert!(
        mass.volume_m3 > plate_volume,
        "pin mirror example should fuse mirrored pins onto plate: {} vs {}",
        mass.volume_m3,
        plate_volume
    );
}

#[test]
fn robot_joint_incremental_regeneration_skips_unchanged_upstream() {
    use opencad_feature::RegenerationCache;

    let kernel = OcctGeometryKernel::new();
    let registry = FeatureRegistry::with_defaults();
    let mut model = opencad_feature::robot_joint_actuator_housing().expect("model");
    let mut params = opencad_graph::robot_joint_housing_parameters();
    let mut cache = RegenerationCache::with_backend("occt");

    let cold = model
        .regenerate_with_cache(&kernel, &registry, Some(&params), None, &mut cache)
        .expect("cold regen");
    assert_eq!(cold.regenerated.len(), 22);
    let cold_mass = kernel
        .mass_properties(model.active_body().expect("body"), 2700.0)
        .expect("mass")
        .mass_kg;

    // Unchanged inputs: every node served from cache, zero kernel calls.
    let warm = model
        .regenerate_with_cache(&kernel, &registry, Some(&params), None, &mut cache)
        .expect("warm regen");
    assert_eq!(warm.regenerated.len(), 0);
    assert_eq!(warm.cached_nodes.len(), 22);
    assert_eq!(warm.trace.geometry_kernel_call_count, 0);
    let warm_mass = kernel
        .mass_properties(model.active_body().expect("body"), 2700.0)
        .expect("mass")
        .mass_kg;
    assert!(
        (warm_mass - cold_mass).abs() < 1e-9,
        "cached regeneration must match cold mass: {warm_mass} vs {cold_mass}"
    );
    assert_eq!(
        cold.trace.output_hashes_sha256, warm.trace.output_hashes_sha256,
        "cached outputs must keep identical content hashes"
    );

    // Editing upper_hub_height re-executes the hub and downstream only.
    params
        .set_expr("param:upper_hub_height", "42 mm")
        .expect("edit hub height");
    let incremental = model
        .regenerate_with_cache(&kernel, &registry, Some(&params), None, &mut cache)
        .expect("incremental regen");
    assert!(
        incremental
            .regenerated
            .iter()
            .any(|id| id == "feature:upper_hub"),
        "upper hub must re-execute"
    );
    assert!(
        incremental
            .cached_nodes
            .iter()
            .any(|id| id == "feature:joint_base"),
        "base plate must be served from cache"
    );
    assert!(
        incremental
            .cached_nodes
            .iter()
            .any(|id| id == "feature:lower_hub"),
        "lower hub must be served from cache"
    );
    assert!(
        !incremental
            .regenerated
            .iter()
            .any(|id| id == "feature:joint_base"),
        "base plate must not re-execute"
    );
    let inc_mass = kernel
        .mass_properties(model.active_body().expect("body"), 2700.0)
        .expect("mass")
        .mass_kg;
    assert!(inc_mass > cold_mass, "longer hub must increase mass");

    // A fresh model: changing bolt_circle_radius re-executes the PCD pattern
    // and downstream while the hubs and shaft stay cached.
    let mut model2 = opencad_feature::robot_joint_actuator_housing().expect("model");
    let mut params2 = opencad_graph::robot_joint_housing_parameters();
    let mut cache2 = RegenerationCache::with_backend("occt");
    model2
        .regenerate_with_cache(&kernel, &registry, Some(&params2), None, &mut cache2)
        .expect("cold regen");
    params2
        .set_expr("param:bolt_circle_radius", "50 mm")
        .expect("edit bolt circle radius");
    let pattern = model2
        .regenerate_with_cache(&kernel, &registry, Some(&params2), None, &mut cache2)
        .expect("incremental regen");
    assert!(
        pattern
            .regenerated
            .iter()
            .any(|id| id == "feature:pcd_fasteners"),
        "PCD pattern must re-execute"
    );
    assert!(
        pattern
            .cached_nodes
            .iter()
            .any(|id| id == "feature:shaft_bore"),
        "shaft bore must be served from cache"
    );
    assert!(
        !pattern
            .regenerated
            .iter()
            .any(|id| id == "feature:shaft_bore"),
        "shaft bore must not re-execute"
    );
}

#[test]
fn robot_joint_actuator_assertions_pass_after_regeneration() {
    use opencad_ai::{evaluate_assertions, required_assertions_pass, AssertionContext};
    use opencad_core::{Assertion, AssertionKind, AssertionSeverity};
    use opencad_feature::robot_joint_actuator_housing;
    use opencad_graph::robot_joint_housing_parameters;

    let mut model = robot_joint_actuator_housing().expect("model");
    let params = robot_joint_housing_parameters();
    let kernel = OcctGeometryKernel::new();
    let registry = FeatureRegistry::with_defaults();
    let report = model
        .regenerate(&kernel, &registry, Some(&params), None)
        .expect("regen");
    let body = model.active_body().expect("body");
    let mass = kernel.mass_properties(body, 2700.0).expect("mass").mass_kg;
    let bounds = kernel.bounding_box(body).expect("bounds");
    let bounding_box_size_m = [
        bounds.max[0] - bounds.min[0],
        bounds.max[1] - bounds.min[1],
        bounds.max[2] - bounds.min[2],
    ];

    // The actuator acceptance: mass range, overall bounds, parameter range, and
    // body count, all unit-explicit and Required (MCAD-P6-004).
    let assertions = vec![
        Assertion::new(
            "assertion:mass",
            "Actuator mass",
            AssertionSeverity::Required,
            AssertionKind::MassRange {
                min_kg: 0.58,
                max_kg: 0.65,
            },
        ),
        Assertion::new(
            "assertion:param",
            "Upper hub height",
            AssertionSeverity::Required,
            AssertionKind::ParameterRange {
                parameter_name: "upper_hub_height".into(),
                min_m: 0.020,
                max_m: 0.050,
            },
        ),
        Assertion::new(
            "assertion:body_count",
            "Body count",
            AssertionSeverity::Required,
            AssertionKind::BodyCount { expected: 1 },
        ),
        Assertion::new(
            "assertion:bbox",
            "Overall bounds",
            AssertionSeverity::Required,
            AssertionKind::BoundingBoxWithin {
                max_m: [0.3, 0.3, 0.2],
            },
        ),
    ];
    let values = opencad_graph::evaluate_param_graph(&params).expect("params");
    let context = AssertionContext {
        parameter_values: values.into_iter().collect(),
        mass_kg: Some(mass),
        bounding_box_size_m: Some(bounding_box_size_m),
        body_count: Some(1),
        reference_provenance: report.reference_provenance.clone(),
        assembly_dof: None,
        interference_count: None,
        motion_interference: Default::default(),
    };
    let results = evaluate_assertions(&assertions, &context);
    assert!(
        required_assertions_pass(&results),
        "actuator assertions must pass: {results:?}"
    );
    assert_eq!(results.len(), 4);

    // Valid B-Rep that violates a Required assertion must be rejected.
    let violating = Assertion::new(
        "assertion:mass_violating",
        "Impossible mass",
        AssertionSeverity::Required,
        AssertionKind::MassRange {
            min_kg: 0.01,
            max_kg: 0.02,
        },
    );
    let results = evaluate_assertions(&[violating], &context);
    assert!(!required_assertions_pass(&results));
}

#[test]
fn example_bracket_regenerates_with_occt() {
    let path = workspace_root().join("examples/bracket.ocad.d");
    validate_expanded_dir(&path).expect("validate");
    let doc = read_expanded_dir(&path).expect("read");
    let params = doc.parameters.clone();
    let semantic_refs = doc.semantic_refs.clone();
    let mut model = doc.into_part_model();
    let kernel = OcctGeometryKernel::new();
    let registry = FeatureRegistry::with_defaults();
    let report = model
        .regenerate(
            &kernel,
            &registry,
            Some(&params),
            if semantic_refs.is_empty() {
                None
            } else {
                Some(&semantic_refs)
            },
        )
        .expect("regen");
    assert!(model.active_body().is_some());

    // MCAD-P6-003: every persisted semantic reference resolves with exact
    // provenance on a stable fixture and is pinned to a current kernel face.
    assert!(
        !report.reference_provenance.is_empty(),
        "bracket regenerated with semantic refs must report reference provenance"
    );
    for provenance in &report.reference_provenance {
        assert!(
            !provenance.status.is_unresolved(),
            "bracket reference '{}' must resolve exactly, got {:?}: {}",
            provenance.ref_id,
            provenance.status,
            provenance.reason
        );
        assert!(
            provenance.resolved_kernel_id.is_some(),
            "bracket reference '{}' must pin a kernel id",
            provenance.ref_id
        );
    }
}
