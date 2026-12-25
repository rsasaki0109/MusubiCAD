//! MCAD-P17-025 / ADR-121: shells with walls or hollows below 1 mm have an exact
//! solid and a closed display mesh (integration test: requires OCCT).
#![cfg(feature = "occt")]
use opencad_core::Length;
use opencad_geometry::{
    BooleanOp, ExtrudeExtent, ExtrudeOperation, FacePick, GeometryKernel, KernelBody, MeshSet,
    SketchPlacement, SolvedSketch, TessellationSettings,
};
use opencad_kernel_occt::OcctGeometryKernel;
use std::collections::BTreeMap;

const SIZE_MM: [f64; 3] = [40., 30., 10.];

fn block(kernel: &OcctGeometryKernel, low: [f64; 3], high: [f64; 3]) -> KernelBody {
    let [low, high] = [low, high].map(|p| p.map(|v| v * 1e-3));
    let wire = kernel
        .make_wire_from_sketch(&SolvedSketch {
            profile_ref: "outline".into(),
            points: vec![
                [low[0], low[1]],
                [high[0], low[1]],
                [high[0], high[1]],
                [low[0], high[1]],
            ],
            closed: true,
            circle: None,
            ellipse: None,
            cubic_bezier: None,
            segments: Vec::new(),
            placement: Some(SketchPlacement {
                origin_m: [0., 0., low[2]],
                ..SketchPlacement::global_xy()
            }),
        })
        .unwrap();
    let extent = ExtrudeExtent::Distance {
        length: Length::from_meters(high[2] - low[2]),
    };
    kernel
        .extrude(wire, extent, ExtrudeOperation::NewBody, None, [0., 0., 1.])
        .unwrap()
}

/// Volume in mm3 of a mesh whose edges all match in opposite pairs.
fn closed_volume(mesh: &MeshSet) -> f64 {
    let mut edges = BTreeMap::new();
    let mut volume = 0.;
    for t in mesh.indices.chunks_exact(3) {
        let p = [0, 1, 2].map(|i| mesh.positions[t[i] as usize].map(|v| f64::from(v) * 1e3));
        for i in 0..3 {
            let key = |p: [f64; 3]| p.map(|v| (v * 1e4).round() as i64);
            let (a, b) = (key(p[i]), key(p[(i + 1) % 3]));
            assert_ne!(a, b, "degenerate triangle {p:?}");
            *edges.entry((a.min(b), a.max(b))).or_insert(0) += if a < b { 1 } else { -1 };
        }
        volume += (0..3)
            .map(|i| {
                let (j, k) = ((i + 1) % 3, (i + 2) % 3);
                p[0][i] * (p[1][j] * p[2][k] - p[1][k] * p[2][j])
            })
            .sum::<f64>()
            / 6.;
    }
    assert!(edges.values().all(|balance| *balance == 0), "open mesh");
    volume
}

fn check(kernel: &OcctGeometryKernel, body: &KernelBody, expected: f64, label: &str) {
    let volume = kernel.mass_properties(body, 1.).unwrap().volume_m3 * 1e9;
    let mesh = kernel
        .tessellate(body, &TessellationSettings::default())
        .unwrap();
    let displayed = closed_volume(&mesh);
    println!("{label}: want {expected} solid {volume} mesh {displayed}");
    assert!((volume - expected).abs() < 1e-3, "{label}: solid {volume}");
    assert!((displayed - expected).abs() < 0.01, "{label}: {displayed}");
}

#[test]
fn shells_with_thin_walls_or_small_hollows_are_exact() {
    let kernel = OcctGeometryKernel::new();
    let top = FacePick {
        point_m: [0.020, 0.015, 0.010],
        normal: [0., 0., 1.],
    };
    let side = FacePick {
        point_m: [0.040, 0.015, 0.005],
        normal: [1., 0., 0.],
    };
    for (pick, [x, y, z], walls) in [
        (
            &top,
            [2., 2., 1.],
            &[0.05, 0.1, 0.3, 0.6, 0.8, 2., 8.9, 9., 9.5, 9.9][..],
        ),
        (
            &side,
            [1., 2., 2.],
            &[0.05, 0.3, 0.7, 2., 4.4, 4.5, 4.8, 4.95][..],
        ),
    ] {
        for t in walls {
            let body = block(&kernel, [0.; 3], SIZE_MM);
            let shelled = kernel
                .shell_body(body, t * 1e-3, std::slice::from_ref(pick))
                .unwrap();
            let hollow = (SIZE_MM[0] - x * t) * (SIZE_MM[1] - y * t) * (SIZE_MM[2] - z * t);
            check(&kernel, &shelled, 12000. - hollow, &format!("wall {t} mm"));
        }
    }
}

/// Thin parts that are not shells were never affected; keep it that way.
#[test]
fn thin_frames_from_other_features_mesh_closed() {
    let kernel = OcctGeometryKernel::new();
    for t in [0.05, 0.3, 0.6, 1.] {
        let outer = block(&kernel, [0.; 3], SIZE_MM);
        let inner = block(
            &kernel,
            [t, t, -1.],
            [SIZE_MM[0] - t, SIZE_MM[1] - t, SIZE_MM[2] + 1.],
        );
        let frame = kernel.boolean(outer, inner, BooleanOp::Subtract).unwrap();
        let hollow = (SIZE_MM[0] - 2. * t) * (SIZE_MM[1] - 2. * t) * SIZE_MM[2];
        check(&kernel, &frame, 12000. - hollow, &format!("frame {t} mm"));
        let outer = block(&kernel, [0.; 3], SIZE_MM);
        let pocket = block(
            &kernel,
            [t, t, t],
            [SIZE_MM[0] - t, SIZE_MM[1] - t, SIZE_MM[2] + 1.],
        );
        let tray = kernel.boolean(outer, pocket, BooleanOp::Subtract).unwrap();
        let hollow = (SIZE_MM[0] - 2. * t) * (SIZE_MM[1] - 2. * t) * (SIZE_MM[2] - t);
        check(&kernel, &tray, 12000. - hollow, &format!("tray {t} mm"));
        let sheet = block(&kernel, [0.; 3], [SIZE_MM[0], SIZE_MM[1], t]);
        check(&kernel, &sheet, 1200. * t, &format!("sheet {t} mm"));
    }
}

/// Shelling uses a scaled copy, so face numbers and history must still belong to
/// the original order.
#[test]
fn face_numbers_and_history_survive_the_scaled_copy() {
    let kernel = OcctGeometryKernel::new();
    let block = block(&kernel, [0.; 3], SIZE_MM);
    let top = FacePick {
        point_m: [0.020, 0.015, 0.010],
        normal: [0., 0., 1.],
    };
    let shelled = kernel
        .shell_body(block.clone(), 0.002, std::slice::from_ref(&top))
        .unwrap();
    let planes = |body: &KernelBody| {
        let mesh = kernel
            .tessellate(body, &TessellationSettings::default())
            .unwrap();
        let mut planes = BTreeMap::new();
        for (t, face) in mesh.indices.chunks_exact(3).zip(&mesh.triangle_face_ids) {
            let corners = [0, 1, 2].map(|k| mesh.positions[t[k] as usize]);
            for (i, values) in [0, 1, 2].map(|i| corners.map(|p| p[i])).iter().enumerate() {
                if values.iter().all(|v| (v - values[0]).abs() < 1e-7) {
                    planes.insert(*face, (i, (values[0] * 1e6).round() as i64));
                }
            }
        }
        planes
    };
    let (before, after) = (planes(&block), planes(&shelled));
    assert_eq!((before.len(), after.len()), (6, 11));
    let history = kernel.face_derivation_history(&shelled);
    let kept: Vec<_> = history
        .iter()
        .filter(|(post, source)| after[post] == before[source])
        .collect();
    assert_eq!(kept.len(), 5, "{history:?} {before:?} {after:?}");
}
