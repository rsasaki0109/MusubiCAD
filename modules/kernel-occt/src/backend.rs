use std::cell::RefCell;

use opencad_core::{OpenCadError, Result, TopoRefId};
use opencad_geometry::topo_sync::EdgeRefDiscovery;
use opencad_geometry::{
    BooleanOp, BoundingBox, ExtrudeExtent, ExtrudeOperation, FacePick, FilletEdgeSelector,
    GeometryKernel, HelixSpec, KernelBody, KernelWire, MassProperties, MeshSet, RevolveInput,
    RevolveOperation, RigidTransform, SolvedSketch, TessellationSettings,
};

use crate::convert::{map_occt_error, sketch_to_edges, sketch_to_edges_on_plane};
#[cfg(feature = "occt")]
use crate::store::derived_faces;
use crate::store::KernelStore;

#[cfg(feature = "occt")]
use cadrum::{DMat3, DQuat, DVec3, Edge, ProfileOrient, Solid};

/// Smallest helix radius, in metres, a helical sweep accepts: a profile
/// centre closer to the axis than this has no defined start direction.
#[cfg(feature = "occt")]
const HELIX_MIN_RADIUS_M: f64 = 1e-9;

/// World-space centre of a closed profile: the circle centre, or the mean
/// of its solved points, mapped through the sketch placement.
#[cfg(feature = "occt")]
fn profile_centre_m(profile: &SolvedSketch) -> Result<[f64; 3]> {
    let placement = profile
        .placement
        .unwrap_or(opencad_geometry::SketchPlacement::global_xy());
    let [u, v] = match profile.circle {
        Some(circle) => circle.center_m,
        None if !profile.points.is_empty() => {
            let n = profile.points.len() as f64;
            let (u, v) = profile
                .points
                .iter()
                .fold((0.0, 0.0), |(u, v), p| (u + p[0], v + p[1]));
            [u / n, v / n]
        }
        None => return Err(OpenCadError::validation("profile has no points")),
    };
    Ok(placement.map_point(u, v))
}

/// STEP files and the shells of ADR-121 use millimetres;
/// kernel lengths are metres.
#[cfg(feature = "occt")]
const MILLIMETRES_PER_METRE: f64 = 1000.0;

#[cfg(feature = "occt")]
fn rotation_matrix_to_axis_angle(rotation: [[f64; 3]; 3]) -> (DVec3, f64) {
    let matrix = DMat3::from_cols(
        DVec3::new(rotation[0][0], rotation[1][0], rotation[2][0]),
        DVec3::new(rotation[0][1], rotation[1][1], rotation[2][1]),
        DVec3::new(rotation[0][2], rotation[1][2], rotation[2][2]),
    );
    let (axis, angle) = DQuat::from_mat3(&matrix).to_axis_angle();
    (axis, angle)
}

/// Smallest relative volume loss accepted from a shell operation
/// (dimensionless).  Smaller losses mean OCCT returned the input unchanged.
#[cfg(feature = "occt")]
const SHELL_MIN_VOLUME_LOSS: f64 = 1e-9;

/// Largest distance from a face boundary point to a face pick's plane, in
/// metres.
#[cfg(feature = "occt")]
const FACE_PICK_PLANE_TOLERANCE_M: f64 = 1e-6;

/// Chordal deflection used to sample face boundary edges for picking, in
/// metres.
#[cfg(feature = "occt")]
const FACE_PICK_SAMPLE_DEFLECTION_M: f64 = 1e-5;

/// Points along the boundary of a face.
#[cfg(feature = "occt")]
fn boundary_samples(face: &cadrum::Face) -> Vec<DVec3> {
    let sampling = cadrum::Tessellation {
        deflection_linear: FACE_PICK_SAMPLE_DEFLECTION_M,
        deflection_angular: 0.1,
        relative_linear: false,
    };
    face.iter_edge()
        .flat_map(|edge| {
            let mut points = edge.approximation_segments(sampling);
            points.push(edge.start_point());
            points.push(edge.end_point());
            points
        })
        .collect()
}

/// Point and unit normal of the plane that holds all `samples`, if they span one
/// within `FACE_PICK_PLANE_TOLERANCE_M`.
#[cfg(feature = "occt")]
fn sampled_plane(samples: &[DVec3]) -> Option<(DVec3, DVec3)> {
    let origin = *samples.first()?;
    let longest = |vectors: &mut dyn Iterator<Item = DVec3>| {
        vectors.max_by(|a, b| a.length_squared().total_cmp(&b.length_squared()))
    };
    let along = longest(&mut samples.iter().map(|p| *p - origin))?.normalize_or_zero();
    let across = longest(&mut samples.iter().map(|p| along.cross(*p - origin)))?;
    // Boundaries on one line, within the tolerance, do not define a plane.
    if across.length() <= FACE_PICK_PLANE_TOLERANCE_M {
        return None;
    }
    let plane = (origin, across.normalize());
    in_plane(samples, plane).then_some(plane)
}

#[cfg(feature = "occt")]
fn in_plane(samples: &[DVec3], (point, normal): (DVec3, DVec3)) -> bool {
    samples
        .iter()
        .all(|sample| (*sample - point).dot(normal).abs() <= FACE_PICK_PLANE_TOLERANCE_M)
}

/// Find the one face of `solid` matching `pick`.
///
/// A face matches when every sampled point of its boundary edges lies within
/// `FACE_PICK_PLANE_TOLERANCE_M` of the plane through `pick.point_m` with
/// normal `pick.normal`, so picks select planar faces.  Among matches, the
/// face whose boundary-sample centroid is nearest the pick point wins; two
/// equally near faces are ambiguous and fail.  (`Face::project` is avoided:
/// cadrum panics when OCCT cannot project onto a face.)
#[cfg(feature = "occt")]
pub(crate) fn pick_face<'a>(solid: &'a Solid, pick: &FacePick) -> Result<&'a cadrum::Face> {
    let point = DVec3::from_array(pick.point_m);
    let normal = DVec3::from_array(pick.normal).normalize_or_zero();
    if normal == DVec3::ZERO {
        return Err(OpenCadError::validation(
            "face pick normal must be non-zero",
        ));
    }
    let mut best: Option<(f64, &cadrum::Face)> = None;
    let mut tied = false;
    for face in solid.iter_face() {
        let samples = boundary_samples(face);
        if samples.is_empty() || !in_plane(&samples, (point, normal)) {
            continue;
        }
        let centroid = samples.iter().copied().sum::<DVec3>() / samples.len() as f64;
        let distance = (centroid - point).length();
        match best {
            Some((best_distance, _))
                if (distance - best_distance).abs() <= FACE_PICK_PLANE_TOLERANCE_M =>
            {
                tied = true;
            }
            Some((best_distance, _)) if distance > best_distance => {}
            _ => {
                best = Some((distance, face));
                tied = false;
            }
        }
    }
    match (best, tied) {
        (Some((_, face)), false) => Ok(face),
        (Some(_), true) => Err(OpenCadError::validation(format!(
            "face pick at {:?} m matches more than one face",
            pick.point_m
        ))),
        (None, _) => Err(OpenCadError::validation(format!(
            "face pick at {:?} m with normal {:?} matches no planar face of the body",
            pick.point_m, pick.normal
        ))),
    }
}

#[cfg(feature = "occt")]
fn collect_body_member_ids(store: &KernelStore, body_id: u64) -> Result<Vec<u64>> {
    let mut pending = vec![(body_id, 0_usize)];
    let mut solids = Vec::new();
    let mut visits = 0_usize;
    while let Some((id, depth)) = pending.pop() {
        visits += 1;
        if depth > 64 || visits > 100_000 {
            return Err(OpenCadError::validation(
                "compound depth/member budget exceeded",
            ));
        }
        if let Some(members) = store.compound_member_ids(id) {
            if pending.len().saturating_add(members.len()) > 100_000 {
                return Err(OpenCadError::validation("compound member budget exceeded"));
            }
            pending.extend(members.iter().rev().map(|member| (*member, depth + 1)));
        } else if store.body(id).is_some() {
            solids.push(id);
        } else {
            return Err(OpenCadError::not_found(format!("body {id}")));
        }
    }
    if solids.is_empty() {
        return Err(OpenCadError::validation("compound contains no solids"));
    }
    Ok(solids)
}

#[cfg(feature = "occt")]
fn collect_body_solids(store: &KernelStore, body_id: u64) -> Result<Vec<Solid>> {
    collect_body_member_ids(store, body_id)?
        .into_iter()
        .map(|id| {
            store
                .body(id)
                .cloned()
                .ok_or_else(|| OpenCadError::not_found(format!("body {id}")))
        })
        .collect()
}

/// Map each face address of a deep copy to its 1-based enumeration index
/// (ADR-018).  A deep copy shares no topology, so the map is one-to-one;
/// shared addresses (only possible on a solid that was not copied) fail.
#[cfg(feature = "occt")]
fn face_indices(solid: &Solid, offset: u64) -> Result<std::collections::HashMap<u64, u64>> {
    let mut map = std::collections::HashMap::new();
    for (index, face) in solid.iter_face().enumerate() {
        if map.insert(face.id(), offset + index as u64 + 1).is_some() {
            return Err(OpenCadError::Other(
                "solid shares face topology; enumerate a deep copy".into(),
            ));
        }
    }
    Ok(map)
}

#[cfg(feature = "occt")]
fn merge_bounding_boxes(mut merged: BoundingBox, next: BoundingBox) -> BoundingBox {
    merged.min = [
        merged.min[0].min(next.min[0]),
        merged.min[1].min(next.min[1]),
        merged.min[2].min(next.min[2]),
    ];
    merged.max = [
        merged.max[0].max(next.max[0]),
        merged.max[1].max(next.max[1]),
        merged.max[2].max(next.max[2]),
    ];
    merged
}

#[cfg(feature = "occt")]
fn collect_edges(solid: &Solid, selector: FilletEdgeSelector) -> Vec<&Edge> {
    match selector {
        FilletEdgeSelector::All => solid.iter_edge().collect(),
        FilletEdgeSelector::TopPerimeter => {
            let bb = solid.bounding_box();
            let z_max = bb[1].z;
            let eps = 1e-6;
            solid
                .iter_edge()
                .filter(|e| {
                    [e.start_point(), e.end_point()]
                        .iter()
                        .all(|p| (p.z - z_max).abs() < eps)
                })
                .collect()
        }
        // Kernel IDs are 1-based enumeration indices (ADR-018).
        FilletEdgeSelector::FacePerimeter { kernel_face_id } => kernel_face_id
            .checked_sub(1)
            .and_then(|index| solid.iter_face().nth(index as usize))
            .map(|face| {
                let ids: Vec<u64> = face.iter_edge().map(|edge| edge.id()).collect();
                solid
                    .iter_edge()
                    .filter(|edge| ids.contains(&edge.id()))
                    .collect()
            })
            .unwrap_or_default(),
        FilletEdgeSelector::KernelEdges { kernel_edge_ids } => solid
            .iter_edge()
            .enumerate()
            .filter(|(index, _)| kernel_edge_ids.contains(&(*index as u64 + 1)))
            .map(|(_, edge)| edge)
            .collect(),
        FilletEdgeSelector::EdgeRole { role } => {
            let bb = solid.bounding_box();
            let bbox = [[bb[0].x, bb[0].y, bb[0].z], [bb[1].x, bb[1].y, bb[1].z]];
            if !role.starts_with("top@") {
                // ADR-119: a corner role names one edge. A corner split by a
                // slot has several, and none of them may stand in for it.
                let corners: Vec<&Edge> = solid
                    .iter_edge()
                    .filter(|edge| {
                        vertical_corner_role(edge, &bbox).as_deref() == Some(role.as_str())
                    })
                    .collect();
                return if corners.len() == 1 {
                    corners
                } else {
                    Vec::new()
                };
            }
            // Same admission as `discover_edges_from_solid`: these roles name
            // edges at the top of the body. A closed edge has no chord to
            // orient, so it carries no role here.
            let (z_max, eps) = (bb[1].z, 1e-6);
            let mut matches: Vec<(&Edge, f64)> = solid
                .iter_edge()
                .filter_map(|edge| {
                    let start = edge.start_point();
                    let end = edge.end_point();
                    let midpoint = [
                        (start.x + end.x) * 0.5,
                        (start.y + end.y) * 0.5,
                        (start.z + end.z) * 0.5,
                    ];
                    if (midpoint[2] - z_max).abs() > eps || (end - start).length() <= eps {
                        return None;
                    }
                    let tangent =
                        normalize_vec3([end.x - start.x, end.y - start.y, end.z - start.z]);
                    let edge_role = top_edge_role(&midpoint, &tangent, &bbox);
                    if edge_role != role {
                        return None;
                    }
                    let length = ((end.x - start.x).powi(2)
                        + (end.y - start.y).powi(2)
                        + (end.z - start.z).powi(2))
                    .sqrt();
                    Some((edge, length))
                })
                .collect();
            matches.sort_by(|left, right| {
                right
                    .1
                    .partial_cmp(&left.1)
                    .unwrap_or(std::cmp::Ordering::Equal)
            });
            matches.into_iter().take(1).map(|(edge, _)| edge).collect()
        }
    }
}

#[cfg(feature = "occt")]
fn discover_edges_from_solid(solid: &Solid) -> Vec<EdgeRefDiscovery> {
    let bb = solid.bounding_box();
    let z_max = bb[1].z;
    let eps = 1e-6;
    let bbox = [[bb[0].x, bb[0].y, bb[0].z], [bb[1].x, bb[1].y, bb[1].z]];
    // Kernel edge IDs are 1-based enumeration indices (ADR-018).
    solid
        .iter_edge()
        .enumerate()
        .filter_map(|(index, edge)| {
            let start = edge.start_point();
            let end = edge.end_point();
            let midpoint = [
                (start.x + end.x) * 0.5,
                (start.y + end.y) * 0.5,
                (start.z + end.z) * 0.5,
            ];
            let vertical = vertical_corner_role(edge, &bbox);
            if vertical.is_none() && (midpoint[2] - z_max).abs() > eps {
                return None;
            }
            let tangent = normalize_vec3([end.x - start.x, end.y - start.y, end.z - start.z]);
            let length_m = [end.x - start.x, end.y - start.y, end.z - start.z];
            let length =
                (length_m[0] * length_m[0] + length_m[1] * length_m[1] + length_m[2] * length_m[2])
                    .sqrt();
            let role = vertical.unwrap_or_else(|| top_edge_role(&midpoint, &tangent, &bbox));
            Some(EdgeRefDiscovery {
                kernel_edge_id: index as u64 + 1,
                role,
                midpoint_m: [midpoint[0] as f32, midpoint[1] as f32, midpoint[2] as f32],
                tangent_m: [tangent[0] as f32, tangent[1] as f32, tangent[2] as f32],
                length_m: length as f32,
                feature_id: None,
            })
        })
        .collect()
}

#[cfg(feature = "occt")]
fn normalize_vec3(vector: [f64; 3]) -> [f64; 3] {
    let len = (vector[0] * vector[0] + vector[1] * vector[1] + vector[2] * vector[2]).sqrt();
    if len <= 1e-12 {
        return [1.0, 0.0, 0.0];
    }
    [vector[0] / len, vector[1] / len, vector[2] / len]
}

/// ADR-119: `+x@+y` and the like name a straight edge parallel to Z where two
/// lateral sides of the body's bounding box meet.
#[cfg(feature = "occt")]
fn vertical_corner_role(edge: &Edge, bb: &[[f64; 3]; 2]) -> Option<String> {
    let eps = 1e-6;
    let (start, end) = (edge.start_point(), edge.end_point());
    let side = |a: f64, b: f64, axis: usize, name: &str| {
        let on = |plane: f64| (a - plane).abs() <= eps && (b - plane).abs() <= eps;
        if on(bb[1][axis]) {
            Some(format!("+{name}"))
        } else if on(bb[0][axis]) {
            Some(format!("-{name}"))
        } else {
            None
        }
    };
    let (x, y) = (side(start.x, end.x, 0, "x")?, side(start.y, end.y, 1, "y")?);
    // An arc between the same points leaves the corner at an angle.
    let straight = [edge.start_tangent(), edge.end_tangent()]
        .iter()
        .all(|t| t.x.hypot(t.y) <= 1e-9 * t.length());
    ((end.z - start.z).abs() > eps && straight).then(|| format!("{x}@{y}"))
}

#[cfg(feature = "occt")]
fn top_edge_role(midpoint: &[f64; 3], tangent: &[f64; 3], bb: &[[f64; 3]; 2]) -> String {
    if tangent[0].abs() >= tangent[1].abs() {
        if midpoint[1] > (bb[0][1] + bb[1][1]) * 0.5 {
            "top@+y".into()
        } else {
            "top@-y".into()
        }
    } else if midpoint[0] > (bb[0][0] + bb[1][0]) * 0.5 {
        "top@+x".into()
    } else {
        "top@-x".into()
    }
}

#[cfg(feature = "occt")]
fn revolve_spine_edge(
    axis: DVec3,
    angle_rad: f64,
    radial_start: Option<DVec3>,
) -> opencad_core::Result<Edge> {
    if angle_rad >= std::f64::consts::TAU - 1e-6 {
        return Edge::circle(1.0, axis).map_err(map_occt_error);
    }

    let helper = if axis.z.abs() < 0.9 {
        DVec3::Z
    } else {
        DVec3::X
    };
    // ADR-112: align the sweep spine with the actual profile's radial side.
    // An unrelated helper start lets a half-turn choose the opposite physical
    // branch when the profile lies on the negative side of the axis.
    let u = radial_start.unwrap_or_else(|| axis.cross(helper).normalize());
    let v = axis.cross(u).normalize();
    let start = u;
    let end = u * angle_rad.cos() + v * angle_rad.sin();
    let mid = u * (angle_rad * 0.5).cos() + v * (angle_rad * 0.5).sin();
    Edge::arc_3pts(start, mid, end).map_err(map_occt_error)
}

/// OpenCASCADE backend via statically linked OCCT (cadrum).
pub struct OcctGeometryKernel {
    store: RefCell<KernelStore>,
}

impl Default for OcctGeometryKernel {
    fn default() -> Self {
        Self::new()
    }
}

impl OcctGeometryKernel {
    pub fn new() -> Self {
        Self {
            store: RefCell::new(KernelStore::new()),
        }
    }

    pub fn occt_version() -> &'static str {
        "OCCT 8.0.0 (cadrum static)"
    }
}

impl GeometryKernel for OcctGeometryKernel {
    fn make_wire_from_sketch(&self, sketch: &SolvedSketch) -> Result<KernelWire> {
        #[cfg(feature = "occt")]
        {
            if let Some(cubic) = sketch.cubic_bezier {
                if !sketch.closed
                    || sketch.circle.is_some()
                    || sketch.ellipse.is_some()
                    || !sketch.points.is_empty()
                    || !sketch.segments.is_empty()
                {
                    return Err(OpenCadError::validation(
                        "cubic input must be one exact closed curve",
                    ));
                }
                let frame = cubic.frame(
                    sketch
                        .placement
                        .unwrap_or(opencad_geometry::SketchPlacement::global_xy()),
                )?;
                let mut store = self.store.borrow_mut();
                let id = store.alloc_id();
                store.cubic_wires.insert(id, frame);
                return Ok(KernelWire::new(id));
            }
            if let Some(ellipse) = sketch.ellipse {
                if !sketch.closed
                    || sketch.circle.is_some()
                    || !sketch.segments.is_empty()
                    || !sketch.points.is_empty()
                {
                    return Err(OpenCadError::validation(
                        "ellipse input must be one exact closed curve",
                    ));
                }
                let frame = ellipse.frame(
                    sketch
                        .placement
                        .unwrap_or(opencad_geometry::SketchPlacement::global_xy()),
                )?;
                let mut store = self.store.borrow_mut();
                let id = store.alloc_id();
                store.ellipse_wires.insert(id, frame);
                return Ok(KernelWire::new(id));
            }
            let edges = sketch_to_edges(sketch)?;
            let id = self.store.borrow_mut().insert_wire(edges);
            if opencad_geometry::validate_arc_sector_profile(sketch).is_ok() {
                self.store.borrow_mut().sector_wires.insert(id);
            }
            Ok(KernelWire::new(id))
        }
        #[cfg(not(feature = "occt"))]
        {
            let _ = sketch;
            Err(OpenCadError::Other("OCCT backend disabled".into()))
        }
    }

    fn extrude(
        &self,
        profile: KernelWire,
        extent: ExtrudeExtent,
        operation: ExtrudeOperation,
        target: Option<KernelBody>,
        direction_m: [f64; 3],
    ) -> Result<KernelBody> {
        #[cfg(feature = "occt")]
        {
            let cubic = self.store.borrow().cubic_wires.get(&profile.0).copied();
            if cubic.is_some()
                && (!matches!(operation, ExtrudeOperation::NewBody)
                    || target.is_some()
                    || matches!(extent, ExtrudeExtent::ThroughAll))
            {
                return Err(OpenCadError::validation(
                    "closed cubic supports distance/symmetric NewBody extrusion only",
                ));
            }
            let ellipse = self.store.borrow().ellipse_wires.get(&profile.0).copied();
            if ellipse.is_some() && matches!(operation, ExtrudeOperation::Join) {
                return Err(OpenCadError::validation(
                    "ellipse join uses the feature new-body plus boolean path",
                ));
            }
            let edges = if ellipse.is_some() || cubic.is_some() {
                Vec::new()
            } else {
                self.store
                    .borrow()
                    .wire(profile.0)
                    .ok_or_else(|| OpenCadError::not_found(format!("wire {}", profile.0)))?
                    .to_vec()
            };

            let length_m = match extent {
                ExtrudeExtent::Distance { length } => length.meters(),
                ExtrudeExtent::Symmetric { length } => length.meters() * 2.0,
                ExtrudeExtent::ThroughAll => 1.0,
                ExtrudeExtent::Reversed { .. }
                | ExtrudeExtent::ReversedThroughAll
                | ExtrudeExtent::ThroughAllBothSides
                | ExtrudeExtent::TwoSided { .. } => return Err(ExtrudeExtent::not_forward()),
            };
            if length_m <= 0.0 {
                return Err(OpenCadError::validation("extrude length must be positive"));
            }

            let dir_len =
                (direction_m[0].powi(2) + direction_m[1].powi(2) + direction_m[2].powi(2)).sqrt();
            if dir_len <= 1e-12 {
                return Err(OpenCadError::validation(
                    "extrude direction must be a non-zero vector",
                ));
            }
            let direction = DVec3::new(
                direction_m[0] / dir_len * length_m,
                direction_m[1] / dir_len * length_m,
                direction_m[2] / dir_len * length_m,
            );

            let solid = if let Some(frame) = cubic {
                let mut prism = frame.prism(direction_m, length_m)?;
                if matches!(extent, ExtrudeExtent::Symmetric { .. }) {
                    for point in &mut prism.frame.controls_m {
                        for (coordinate, delta) in point.iter_mut().zip(prism.delta_m) {
                            *coordinate -= delta / 2.;
                        }
                    }
                }
                let bytes =
                    crate::ffi::native::cubic_prism(&prism.frame.native_data(), &prism.delta_m)
                        .map_err(|e| OpenCadError::validation(e.to_string()))?;
                let mut solids = Solid::read_brep_text(&mut std::io::Cursor::new(bytes))
                    .map_err(map_occt_error)?;
                if solids.len() != 1 {
                    return Err(OpenCadError::validation("cubic prism must yield one solid"));
                }
                solids.remove(0)
            } else if let Some(frame) = ellipse {
                if matches!(extent, ExtrudeExtent::ThroughAll) {
                    return Err(OpenCadError::validation(
                        "ellipse through-all extent requires a future bounded target contract",
                    ));
                }
                let mut prism = frame.prism(direction_m, length_m)?;
                if matches!(extent, ExtrudeExtent::Symmetric { .. }) {
                    for i in 0..3 {
                        prism.frame.center_m[i] -= prism.delta_m[i] / 2.;
                    }
                }
                let bytes =
                    crate::ffi::native::ellipse_prism(&prism.frame.native_data(), &prism.delta_m)
                        .map_err(|e| OpenCadError::validation(e.to_string()))?;
                let mut reader = std::io::Cursor::new(bytes);
                let mut solids = Solid::read_brep_text(&mut reader).map_err(map_occt_error)?;
                if solids.len() != 1 {
                    return Err(OpenCadError::validation(
                        "ellipse prism must yield one solid",
                    ));
                }
                solids.remove(0)
            } else {
                let extruded = Solid::extrude(edges.iter(), direction).map_err(map_occt_error)?;
                if matches!(extent, ExtrudeExtent::Symmetric { .. }) {
                    extruded.translate(direction * -0.5)
                } else {
                    extruded
                }
            };

            if let ExtrudeOperation::Cut = operation {
                let Some(target_body) = target else {
                    return Err(OpenCadError::validation(
                        "cut operation requires target body",
                    ));
                };
                let target_solid = self
                    .store
                    .borrow()
                    .body(target_body.0)
                    .ok_or_else(|| OpenCadError::not_found(format!("body {}", target_body.0)))?
                    .clone();
                let input_faces = face_indices(&target_solid, 0)?;
                let cut = (target_solid - solid).build().map_err(map_occt_error)?;
                let id = self.store.borrow_mut().insert_derived(cut, &input_faces);
                return Ok(KernelBody::new(id));
            }

            let id = self.store.borrow_mut().insert_body(solid);
            if ellipse.is_some() {
                self.store.borrow_mut().ellipse_bodies.insert(id);
            }
            if self.store.borrow().sector_wires.contains(&profile.0) {
                self.store.borrow_mut().sector_bodies.insert(id);
            }
            if cubic.is_some() {
                self.store.borrow_mut().cubic_bodies.insert(id);
            }
            Ok(KernelBody::new(id))
        }
        #[cfg(not(feature = "occt"))]
        {
            let _ = (profile, extent, operation, target, direction_m);
            Err(OpenCadError::Other("OCCT backend disabled".into()))
        }
    }

    fn revolve(&self, input: &RevolveInput) -> Result<KernelBody> {
        if input.sketch.ellipse.is_some() || input.sketch.cubic_bezier.is_some() {
            return Err(OpenCadError::validation(
                "exact ellipse/cubic profiles currently support normal extrusion only",
            ));
        }
        #[cfg(feature = "occt")]
        {
            let sketch = &input.sketch;
            let profile_plane = input.profile_plane;
            let axis_direction_m = input.axis_direction_m;
            let angle_rad = input.angle_rad;
            let operation = input.operation;
            let target = input.target.clone();
            if angle_rad <= 0.0 {
                return Err(OpenCadError::validation("revolve angle must be positive"));
            }
            if angle_rad > std::f64::consts::TAU + 1e-6 {
                return Err(OpenCadError::validation(
                    "revolve angle must not exceed 360° (2π rad)",
                ));
            }

            let axis_len = (axis_direction_m[0].powi(2)
                + axis_direction_m[1].powi(2)
                + axis_direction_m[2].powi(2))
            .sqrt();
            if axis_len <= 1e-12 {
                return Err(OpenCadError::validation(
                    "revolve axis direction must be a non-zero vector",
                ));
            }
            let axis = DVec3::new(
                axis_direction_m[0] / axis_len,
                axis_direction_m[1] / axis_len,
                axis_direction_m[2] / axis_len,
            );

            if !input.axis_origin_m.iter().all(|value| value.is_finite()) {
                return Err(OpenCadError::validation(
                    "revolve axis origin must be finite (m)",
                ));
            }
            // Sweep about an origin-centred spine, then restore world coordinates.
            let edges = sketch_to_edges_on_plane(
                sketch,
                profile_plane,
                input.axis_origin_m.map(|value| -value),
            )?;
            let portable = opencad_geometry::RectangularRevolveGeometry::from_input(input).ok();
            let spine = revolve_spine_edge(
                axis,
                angle_rad,
                portable.map(|g| DVec3::from_array(g.radial_direction)),
            )?;
            let solid = Solid::sweep(
                &edges,
                std::slice::from_ref(&spine),
                ProfileOrient::Up(axis),
            )
            .map_err(map_occt_error)?;
            let solid = solid.translate(DVec3::from_array(input.axis_origin_m));

            match operation {
                RevolveOperation::NewBody => {}
                RevolveOperation::Cut => {
                    let Some(target_body) = target else {
                        return Err(OpenCadError::validation("cut revolve requires target body"));
                    };
                    let target_solid = self
                        .store
                        .borrow()
                        .body(target_body.0)
                        .ok_or_else(|| OpenCadError::not_found(format!("body {}", target_body.0)))?
                        .clone();
                    let input_faces = face_indices(&target_solid, 0)?;
                    let cut = (target_solid - solid).build().map_err(map_occt_error)?;
                    let id = self.store.borrow_mut().insert_derived(cut, &input_faces);
                    return Ok(KernelBody::new(id));
                }
                RevolveOperation::Join => {
                    let new_body = solid;
                    let Some(target_body) = target else {
                        return Err(OpenCadError::validation(
                            "join revolve requires target body",
                        ));
                    };
                    let target_solid = self
                        .store
                        .borrow()
                        .body(target_body.0)
                        .ok_or_else(|| OpenCadError::not_found(format!("body {}", target_body.0)))?
                        .clone();
                    let input_faces = face_indices(&target_solid, 0)?;
                    let joined = (target_solid + new_body).build().map_err(map_occt_error)?;
                    let id = self.store.borrow_mut().insert_derived(joined, &input_faces);
                    return Ok(KernelBody::new(id));
                }
            }

            let id = self.store.borrow_mut().insert_body(solid);
            if portable.is_some() {
                self.store.borrow_mut().revolve_bodies.insert(id);
            }
            Ok(KernelBody::new(id))
        }
        #[cfg(not(feature = "occt"))]
        {
            let _ = input;
            Err(OpenCadError::Other("OCCT backend disabled".into()))
        }
    }

    fn draft_body(
        &self,
        body: KernelBody,
        input: &opencad_geometry::DraftInput,
    ) -> Result<KernelBody> {
        input.validate()?;
        #[cfg(feature = "occt")]
        {
            let store = self.store.borrow();
            let source = store
                .body(body.0)
                .ok_or_else(|| OpenCadError::validation("draft requires one solid body"))?;
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                crate::draft::draft_solid(source, input)
            }))
            .map_err(|_| OpenCadError::validation("OCCT could not evaluate draft faces"))??;
            drop(store);
            let id = self.store.borrow_mut().insert_body(result);
            Ok(KernelBody::new(id))
        }
        #[cfg(not(feature = "occt"))]
        {
            let _ = body;
            Err(OpenCadError::Other("OCCT backend disabled".into()))
        }
    }

    fn cylindrical_stock_geometry(
        &self,
        body: &KernelBody,
        axis_hint: [f64; 3],
    ) -> Result<opencad_geometry::CylindricalStockGeometry> {
        #[cfg(feature = "occt")]
        {
            let store = self.store.borrow();
            if store.compound_members.contains_key(&body.0) {
                return Err(OpenCadError::validation("cylinder compounds unsupported"));
            }
            let solid = store
                .body(body.0)
                .ok_or_else(|| OpenCadError::not_found(format!("stock body {}", body.0)))?;
            let mut bytes = Vec::new();
            Solid::write_brep_text([solid], &mut bytes).map_err(map_occt_error)?;
            let p = crate::ffi::native::cylindrical_stock(&bytes)
                .map_err(|e| OpenCadError::validation(format!("cylinder witness: {e}")))?;
            if p.len() != 11
                || p.iter().any(|v| !v.is_finite())
                || p[8..]
                    .iter()
                    .any(|v| *v < 1. || *v > 3. || v.fract().abs() > f64::EPSILON)
            {
                return Err(OpenCadError::validation("invalid native cylinder witness"));
            }
            opencad_geometry::CylindricalStockGeometry {
                origin_m: [p[0], p[1], p[2]],
                axis: [p[3], p[4], p[5]],
                radius_m: p[6],
                height_m: p[7],
                start_face_id: p[8] as u64,
                end_face_id: p[9] as u64,
                lateral_face_id: p[10] as u64,
            }
            .oriented(axis_hint)
        }
        #[cfg(not(feature = "occt"))]
        {
            let _ = (body, axis_hint);
            Err(OpenCadError::Other("OCCT backend disabled".into()))
        }
    }
    fn cylindrical_stock_rims(
        &self,
        body: &KernelBody,
        axis_hint: [f64; 3],
    ) -> Result<opencad_geometry::CylindricalRimsGeometry> {
        #[cfg(feature = "occt")]
        {
            let stock = self.cylindrical_stock_geometry(body, axis_hint)?;
            let store = self.store.borrow();
            let solid = store
                .body(body.0)
                .ok_or_else(|| OpenCadError::not_found(format!("rim body {}", body.0)))?;
            if solid.iter_face().count() != 3 || solid.iter_edge().count() != 3 {
                return Err(OpenCadError::validation("cylinder rim topology disagrees"));
            }
            let mut bytes = Vec::new();
            Solid::write_brep_text([solid], &mut bytes).map_err(map_occt_error)?;
            let ids = crate::ffi::native::cylindrical_rim_ids(
                &bytes,
                stock.start_face_id,
                stock.end_face_id,
                stock.lateral_face_id,
            )
            .map_err(|e| OpenCadError::validation(format!("cylinder rim incidence: {e}")))?;
            if ids.len() != 2 || ids.iter().any(|id| *id == 0 || *id > 3) {
                return Err(OpenCadError::validation("invalid native cylinder rim IDs"));
            }
            let witness = opencad_geometry::CylindricalRimsGeometry {
                stock,
                start_edge_id: ids[0],
                end_edge_id: ids[1],
            };
            witness.validate_circles(
                &self.circular_edge_geometry(body, witness.start_edge_id)?,
                &self.circular_edge_geometry(body, witness.end_edge_id)?,
            )?;
            Ok(witness)
        }
        #[cfg(not(feature = "occt"))]
        {
            let _ = (body, axis_hint);
            Err(OpenCadError::Other("OCCT backend disabled".into()))
        }
    }

    fn grid_faceted_periodic_cosine(
        &self,
        body: KernelBody,
        input: &opencad_geometry::FacetedCircularFilletInput,
    ) -> Result<KernelBody> {
        #[cfg(feature = "occt")]
        {
            let rims = self.cylindrical_stock_rims(&body, input.axis)?;
            let plan = input.prepare(&rims)?;
            let grid = plan.grid().solid();
            let bytes = crate::ffi::native::triangle_solid(
                &grid.vertices_m().concat(),
                &grid.triangles().concat(),
                grid.mass_properties(1.)?.volume_m3,
            )
            .map_err(|e| OpenCadError::validation(format!("faceted periodic fillet: {e}")))?;
            let placement = plan.placement();
            let matrix: Vec<f64> = (0..3)
                .flat_map(|i| {
                    placement.rotation[i]
                        .into_iter()
                        .chain([placement.translation_m[i]])
                })
                .collect();
            let bytes = crate::ffi::native::place_faceted_solid(
                &bytes,
                &matrix,
                grid.mass_properties(1.)?.volume_m3,
            )
            .map_err(|e| {
                OpenCadError::validation(format!("placed faceted periodic fillet: {e}"))
            })?;
            let mut solids =
                Solid::read_brep_text(&mut std::io::Cursor::new(bytes)).map_err(map_occt_error)?;
            if solids.len() != 1 {
                return Err(OpenCadError::validation(
                    "faceted periodic fillet requires one placed solid",
                ));
            }
            let solid = solids.remove(0);
            let mut store = self.store.borrow_mut();
            let id = store.insert_body(solid);
            store.circular_grid_bodies.insert(id);
            Ok(KernelBody::new(id))
        }
        #[cfg(not(feature = "occt"))]
        {
            let _ = (body, input);
            Err(OpenCadError::validation(
                "faceted periodic fillet requires OCCT",
            ))
        }
    }

    fn draft_cylindrical_stock(
        &self,
        body: KernelBody,
        input: &opencad_geometry::CylindricalDraftInput,
    ) -> Result<KernelBody> {
        #[cfg(feature = "occt")]
        {
            let stock = self.cylindrical_stock_geometry(&body, input.axis_hint)?;
            let [a, b] = input.endpoint_radii(&stock)?;
            let frame = [
                stock.origin_m[0],
                stock.origin_m[1],
                stock.origin_m[2],
                stock.axis[0],
                stock.axis[1],
                stock.axis[2],
                a,
                b,
                stock.height_m,
            ];
            let bytes = crate::ffi::native::cylindrical_frustum(&frame)
                .map_err(|e| OpenCadError::validation(format!("cylindrical draft: {e}")))?;
            let mut solids =
                Solid::read_brep_text(&mut std::io::Cursor::new(bytes)).map_err(map_occt_error)?;
            if solids.len() != 1 {
                return Err(OpenCadError::validation(
                    "draft must produce one frustum solid",
                ));
            }
            let result = solids.remove(0);
            let id = self.store.borrow_mut().insert_body(result);
            Ok(KernelBody::new(id))
        }
        #[cfg(not(feature = "occt"))]
        {
            let _ = (body, input);
            Err(OpenCadError::Other("OCCT backend disabled".into()))
        }
    }

    fn cut_nominal_metric_thread(
        &self,
        body: KernelBody,
        input: &opencad_geometry::NominalThreadInput,
    ) -> Result<KernelBody> {
        #[cfg(feature = "occt")]
        {
            let witness = self.cylindrical_stock_geometry(&body, input.axis_hint)?;
            let g = input.admit(&witness)?;
            let profile = g.profile();
            let mut frame = Vec::new();
            frame.extend(g.origin_m());
            for axis in g.axes() {
                frame.extend(axis);
            }
            let output = crate::ffi::native::nominal_metric_thread(
                &frame,
                profile.major_diameter().meters() / 2.,
                profile.pitch().meters(),
                profile.turns(),
                profile.handedness() == opencad_geometry::ThreadHandedness::Left,
            )
            .map_err(|e| OpenCadError::validation(format!("nominal metric thread: {e}")))?;
            let mut solids =
                Solid::read_brep_text(&mut std::io::Cursor::new(output)).map_err(map_occt_error)?;
            if solids.len() != 1 {
                return Err(OpenCadError::validation("nominal thread must be one solid"));
            }
            let solid = solids
                .pop()
                .ok_or_else(|| OpenCadError::validation("missing nominal thread"))?;
            let mut store = self.store.borrow_mut();
            let id = store.insert_body(solid);
            store.nominal_threads.insert(id, g);
            Ok(KernelBody::new(id))
        }
        #[cfg(not(feature = "occt"))]
        {
            let _ = (body, input);
            Err(OpenCadError::Other("OCCT backend disabled".into()))
        }
    }

    fn add_tapered_rib_stock(
        &self,
        body: KernelBody,
        input: &opencad_geometry::TaperedRibInput,
    ) -> Result<KernelBody> {
        #[cfg(feature = "occt")]
        {
            let witness = self.rectangular_stock_geometry(&body, input.entry)?;
            let g = input.admit(&witness)?;
            let mut frame = Vec::new();
            frame.extend(g.base_center_m);
            frame.extend(g.length_axis);
            frame.extend(g.width_axis);
            frame.extend(g.outward_normal);
            frame.extend([
                g.length_m,
                g.base_thickness_m,
                g.top_thickness_m,
                g.height_m,
            ]);
            let store = self.store.borrow();
            let solid = store
                .body(body.0)
                .ok_or_else(|| OpenCadError::not_found("tapered rib stock"))?;
            let mut bytes = Vec::new();
            Solid::write_brep_text([solid], &mut bytes).map_err(map_occt_error)?;
            drop(store);
            let output = crate::ffi::native::tapered_rib_stock(&bytes, &frame)
                .map_err(|e| OpenCadError::validation(format!("tapered rib: {e}")))?;
            let mut solids =
                Solid::read_brep_text(&mut std::io::Cursor::new(output)).map_err(map_occt_error)?;
            if solids.len() != 1 {
                return Err(OpenCadError::validation("invalid tapered rib output"));
            }
            let solid = solids
                .pop()
                .ok_or_else(|| OpenCadError::validation("missing tapered rib solid"))?;
            Ok(KernelBody::new(self.store.borrow_mut().insert_body(solid)))
        }
        #[cfg(not(feature = "occt"))]
        {
            let _ = (body, input);
            Err(OpenCadError::validation("OCCT backend disabled"))
        }
    }

    fn cut_countersunk_stock(
        &self,
        body: KernelBody,
        cut: &opencad_geometry::CountersinkCut,
    ) -> Result<KernelBody> {
        #[cfg(feature = "occt")]
        {
            let witness = self.rectangular_stock_geometry(&body, cut.entry)?;
            cut.validate(&witness)?;
            let stock = self
                .store
                .borrow()
                .body(body.0)
                .ok_or_else(|| OpenCadError::not_found(format!("body {}", body.0)))?
                .clone();
            let input_faces = face_indices(&stock, 0)?;
            let center = DVec3::from_array(cut.entry.point_m);
            let inward = -DVec3::from_array(cut.entry.normal);
            let bore =
                Solid::cylinder(cut.bore_radius_m, inward * cut.bore_depth_m).translate(center);
            let seat = Solid::cone(
                cut.seat_radius_m,
                cut.bore_radius_m,
                inward * cut.seat_depth_m,
            )
            .translate(center);
            let bored = (stock - bore).build().map_err(map_occt_error)?;
            let result = (bored - seat).build().map_err(map_occt_error)?;
            let id = self.store.borrow_mut().insert_derived(result, &input_faces);
            Ok(KernelBody::new(id))
        }
        #[cfg(not(feature = "occt"))]
        {
            let _ = (body, cut);
            Err(OpenCadError::Other("OCCT backend disabled".into()))
        }
    }

    fn boolean(&self, lhs: KernelBody, rhs: KernelBody, op: BooleanOp) -> Result<KernelBody> {
        #[cfg(feature = "occt")]
        {
            let store = self.store.borrow();
            let left = store
                .body(lhs.0)
                .ok_or_else(|| OpenCadError::not_found(format!("body {}", lhs.0)))?
                .clone();
            let right = store
                .body(rhs.0)
                .ok_or_else(|| OpenCadError::not_found(format!("body {}", rhs.0)))?
                .clone();
            drop(store);
            let input_faces = face_indices(&left, 0)?;

            let expr = match op {
                BooleanOp::Union => left + right,
                BooleanOp::Subtract => left - right,
                BooleanOp::Intersect => left * right,
            };
            let solid = expr.build().map_err(map_occt_error)?;
            let id = self.store.borrow_mut().insert_derived(solid, &input_faces);
            Ok(KernelBody::new(id))
        }
        #[cfg(not(feature = "occt"))]
        {
            let _ = (lhs, rhs, op);
            Err(OpenCadError::Other("OCCT backend disabled".into()))
        }
    }

    fn body_boolean(
        &self,
        target: KernelBody,
        source: KernelBody,
        op: BooleanOp,
    ) -> Result<KernelBody> {
        let body = self.boolean(target, source, op)?;
        #[cfg(feature = "occt")]
        {
            let store = self.store.borrow();
            let solid = store
                .body(body.0)
                .ok_or_else(|| OpenCadError::not_found("boolean output"))?;
            let volume = solid.volume();
            if !volume.is_finite() || volume <= 0.0 {
                return Err(OpenCadError::validation(
                    "body_boolean requires a nonempty solid with finite positive volume",
                ));
            }
        }
        Ok(body)
    }

    fn face_derivation_history(&self, body: &KernelBody) -> Vec<(u64, u64)> {
        #[cfg(feature = "occt")]
        {
            self.store
                .borrow()
                .face_history
                .get(&body.0)
                .cloned()
                .unwrap_or_default()
        }
        #[cfg(not(feature = "occt"))]
        {
            let _ = body;
            Vec::new()
        }
    }

    fn intersection_volume(&self, lhs: &KernelBody, rhs: &KernelBody) -> Result<f64> {
        #[cfg(feature = "occt")]
        {
            let store = self.store.borrow();
            let left = store
                .body(lhs.0)
                .ok_or_else(|| OpenCadError::not_found(format!("body {}", lhs.0)))?
                .clone();
            let right = store
                .body(rhs.0)
                .ok_or_else(|| OpenCadError::not_found(format!("body {}", rhs.0)))?
                .clone();
            drop(store);

            // `build()` rejects a result with zero or several pieces. Interference
            // detection must treat an empty intersection as zero volume, so collect
            // every piece instead and sum the exact volumes.
            let pieces = (left * right).build_vec().map_err(map_occt_error)?;
            let mut volume_m3 = 0.0;
            for piece in pieces {
                volume_m3 += piece.volume();
            }
            Ok(volume_m3)
        }
        #[cfg(not(feature = "occt"))]
        {
            let _ = (lhs, rhs);
            Err(OpenCadError::Other("OCCT backend disabled".into()))
        }
    }

    fn boolean_pieces(
        &self,
        lhs: &KernelBody,
        rhs: &KernelBody,
        op: BooleanOp,
    ) -> Result<Vec<KernelBody>> {
        #[cfg(feature = "occt")]
        {
            let store = self.store.borrow();
            let left = store
                .body(lhs.0)
                .ok_or_else(|| OpenCadError::not_found(format!("body {}", lhs.0)))?
                .clone();
            let right = store
                .body(rhs.0)
                .ok_or_else(|| OpenCadError::not_found(format!("body {}", rhs.0)))?
                .clone();
            drop(store);

            let expr = match op {
                BooleanOp::Union => left + right,
                BooleanOp::Subtract => left - right,
                BooleanOp::Intersect => left * right,
            };
            let pieces = expr.build_vec().map_err(map_occt_error)?;
            let mut store = self.store.borrow_mut();
            Ok(pieces
                .into_iter()
                .map(|piece| KernelBody::new(store.insert_body(piece)))
                .collect())
        }
        #[cfg(not(feature = "occt"))]
        {
            let _ = (lhs, rhs, op);
            Err(OpenCadError::Other("OCCT backend disabled".into()))
        }
    }

    fn rectangular_stock_geometry(
        &self,
        body: &KernelBody,
        pick: FacePick,
    ) -> Result<opencad_geometry::RectangularStockGeometry> {
        #[cfg(feature = "occt")]
        {
            let store = self.store.borrow();
            let solid = store
                .body(body.0)
                .ok_or_else(|| OpenCadError::not_found(format!("stock body {}", body.0)))?;
            if store.compound_members.contains_key(&body.0) {
                return Err(OpenCadError::validation("stock compounds unsupported"));
            }
            let mut bytes = Vec::new();
            Solid::write_brep_text([solid], &mut bytes).map_err(map_occt_error)?;
            let data = crate::ffi::native::rectangular_stock_faces(&bytes)
                .map_err(|e| OpenCadError::validation(format!("stock witness: {e}")))?;
            if data.len() != 90 {
                return Err(OpenCadError::validation("invalid native stock witness"));
            }
            let mut candidates = Vec::new();
            for (index, p) in data.chunks_exact(15).enumerate() {
                let witness = opencad_geometry::RectangularStockGeometry {
                    entry_face_id: index as u64 + 1,
                    origin_m: [p[0], p[1], p[2]],
                    u_axis: [p[3], p[4], p[5]],
                    v_axis: [p[6], p[7], p[8]],
                    outward_normal: [p[9], p[10], p[11]],
                    face_spans_m: [p[12], p[13]],
                    inward_thickness_m: p[14],
                };
                if witness.matches_pick(pick)? {
                    candidates.push(witness);
                }
            }
            if candidates.len() != 1 {
                return Err(OpenCadError::validation(
                    "stock pick has no unique physical face",
                ));
            }
            Ok(candidates[0])
        }
        #[cfg(not(feature = "occt"))]
        {
            let _ = (body, pick);
            Err(OpenCadError::validation("OCCT backend disabled"))
        }
    }

    fn tessellate(&self, body: &KernelBody, settings: &TessellationSettings) -> Result<MeshSet> {
        #[cfg(feature = "occt")]
        {
            let store = self.store.borrow();
            let solids = collect_body_solids(&store, body.0)?;
            let member_ids = collect_body_member_ids(&store, body.0)?;
            let grid_members: Vec<bool> = member_ids
                .iter()
                .map(|id| {
                    store.circular_grid_bodies.contains(id)
                        || store.sector_bodies.contains(id)
                        || store.revolve_bodies.contains(id)
                        || store.ellipse_bodies.contains(id)
                })
                .collect();
            let mut thread = false;
            for id in member_ids {
                if let Some(g) = store.nominal_threads.get(&id) {
                    g.mesh_plan(settings)?;
                    thread = true;
                }
            }
            drop(store);
            // ADR-105: whole ellipse prisms also use these existing oriented
            // triangle display normals. Their BREP/triangle geometry is unchanged.
            // ADR-103: portable arc-sector display faces also use oriented
            // triangle normals; the exact analytic native solid stays intact.
            // ADR-101: marked grid members are actual planar facets. Their
            // display normals come from the oriented physical triangles, not
            // the legacy +Z placeholder or smoothing across adjacent facets.
            let mut faceted_faces = std::collections::BTreeSet::new();
            for (solid, faceted) in solids.iter().zip(grid_members) {
                if faceted {
                    faceted_faces.extend(solid.iter_face().map(|f| f.id()));
                }
            }
            let mut index_of = std::collections::HashMap::new();
            let mut offset = 0;
            for solid in &solids {
                index_of.extend(face_indices(solid, offset)?);
                offset += solid.iter_face().count() as u64;
            }

            let tessellation = cadrum::Tessellation {
                deflection_linear: if thread {
                    settings.linear_deflection / 2.
                } else {
                    settings.linear_deflection
                },
                deflection_angular: settings.angular_deflection_deg.to_radians()
                    / if thread { 2. } else { 1. },
                relative_linear: false,
            };
            let mesh = Solid::mesh(solids.iter(), tessellation).map_err(map_occt_error)?;

            if thread && (mesh.vertices.len() > 100_000 || mesh.indices.len() / 3 > 200_000) {
                return Err(OpenCadError::validation(
                    "native thread mesh budget exceeded",
                ));
            }
            let mut positions: Vec<[f32; 3]> = mesh
                .vertices
                .iter()
                .map(|p| [p.x as f32, p.y as f32, p.z as f32])
                .collect();
            if thread
                && mesh.vertices.iter().zip(&positions).any(|(a, b)| {
                    !a.is_finite()
                        || (*a - DVec3::from_array(b.map(f64::from))).length()
                            > settings.linear_deflection / 2.
                })
            {
                return Err(OpenCadError::validation(
                    "native thread mesh below f32 coordinate precision",
                ));
            }
            let mut normals = vec![[0.0, 0.0, 1.0]; positions.len()];
            if thread {
                let mut accumulated = vec![DVec3::ZERO; positions.len()];
                for tri in mesh.indices.chunks_exact(3) {
                    let p = tri
                        .iter()
                        .map(|i| DVec3::from_array(positions[*i].map(f64::from)))
                        .collect::<Vec<_>>();
                    let n = (p[1] - p[0]).cross(p[2] - p[0]);
                    let original = tri.iter().map(|i| mesh.vertices[*i]).collect::<Vec<_>>();
                    let source_normal =
                        (original[1] - original[0]).cross(original[2] - original[0]);
                    let denominator = n.length() * source_normal.length();
                    if !denominator.is_finite()
                        || denominator <= 0.
                        || n.dot(source_normal) / denominator
                            < (settings.angular_deflection_deg.to_radians() / 2.).cos()
                    {
                        return Err(OpenCadError::validation(
                            "native thread angular precision below f32 resolution",
                        ));
                    }
                    if !n.is_finite() || n.length_squared() <= 0. {
                        return Err(OpenCadError::validation(
                            "native thread has degenerate f32 triangles",
                        ));
                    }
                    for i in tri {
                        accumulated[*i] += n;
                    }
                }
                for (out, n) in normals.iter_mut().zip(accumulated) {
                    if n.length_squared() <= 0. {
                        return Err(OpenCadError::validation("undefined native thread normal"));
                    }
                    *out = n.normalize().to_array().map(|v| v as f32);
                }
            }
            let mut indices: Vec<u32> = mesh.indices.iter().map(|&i| i as u32).collect();
            let triangle_face_ids = mesh
                .face_ids
                .iter()
                .map(|address| {
                    index_of.get(address).copied().ok_or_else(|| {
                        OpenCadError::Other(format!(
                            "tessellation face {address} is not a face of the body"
                        ))
                    })
                })
                .collect::<Result<Vec<u64>>>()?;

            for (triangle, (tri, address)) in
                mesh.indices.chunks_exact(3).zip(&mesh.face_ids).enumerate()
            {
                if !faceted_faces.contains(address) {
                    continue;
                }
                let points = std::array::from_fn::<_, 3, _>(|i| positions[tri[i]]);
                let p = points.map(|p| DVec3::from_array(p.map(f64::from)));
                let normal = (p[1] - p[0]).cross(p[2] - p[0]);
                let original = tri.iter().map(|i| mesh.vertices[*i]).collect::<Vec<_>>();
                let source_normal = (original[1] - original[0]).cross(original[2] - original[0]);
                if !normal.is_finite()
                    || normal.length_squared() <= 0.
                    || normal.dot(source_normal) <= 0.
                {
                    return Err(OpenCadError::validation(
                        "native faceted display below f32 normal precision",
                    ));
                }
                let normal = normal.normalize().to_array().map(|v| v as f32);
                // Duplicating these three display vertices preserves sharp
                // normals even if the tessellator shares corners across faces.
                for (corner, point) in points.into_iter().enumerate() {
                    let index = u32::try_from(positions.len()).map_err(|_| {
                        OpenCadError::validation("faceted display vertex index overflow")
                    })?;
                    positions.push(point);
                    normals.push(normal);
                    indices[triangle * 3 + corner] = index;
                }
            }
            if thread && positions.len() > 100_000 {
                return Err(OpenCadError::validation(
                    "native thread mesh budget exceeded",
                ));
            }

            if thread && solids.len() == 1 {
                let mut edges =
                    std::collections::HashMap::<([u32; 3], [u32; 3]), (u32, i32)>::new();
                for tri in indices.chunks_exact(3) {
                    for j in 0..3 {
                        let a =
                            positions[tri[j] as usize]
                                .map(|v| if v == 0. { 0 } else { v.to_bits() });
                        let b = positions[tri[(j + 1) % 3] as usize].map(|v| {
                            if v == 0. {
                                0
                            } else {
                                v.to_bits()
                            }
                        });
                        let (key, sign) = if a < b { ((a, b), 1) } else { ((b, a), -1) };
                        let pair = edges.entry(key).or_default();
                        pair.0 += 1;
                        pair.1 += sign;
                    }
                }
                if edges
                    .values()
                    .any(|&(count, balance)| count != 2 || balance != 0)
                {
                    return Err(OpenCadError::validation(
                        "native thread f32 mesh is not a closed manifold",
                    ));
                }
            }
            Ok(MeshSet {
                positions,
                normals,
                indices,
                triangle_face_ids,
            })
        }
        #[cfg(not(feature = "occt"))]
        {
            let _ = (body, settings);
            Err(OpenCadError::Other("OCCT backend disabled".into()))
        }
    }

    fn inertia_about_com(
        &self,
        body: &KernelBody,
        density_kg_per_m3: f64,
    ) -> Result<[[f64; 3]; 3]> {
        #[cfg(feature = "occt")]
        {
            let store = self.store.borrow();
            let solids = collect_body_solids(&store, body.0)?;
            // cadrum returns each solid's tensor about the world origin at unit
            // density (mass = volume), so the solids add up directly; shift the
            // sum to the combined centre of mass with the parallel-axis theorem.
            let mut about_origin = [[0.0_f64; 3]; 3];
            let mut volume = 0.0;
            let mut weighted = [0.0_f64; 3];
            for solid in solids {
                let tensor = solid.inertia();
                let columns = [tensor.x_axis, tensor.y_axis, tensor.z_axis];
                for (column, values) in columns.iter().enumerate() {
                    about_origin[0][column] += values.x;
                    about_origin[1][column] += values.y;
                    about_origin[2][column] += values.z;
                }
                let solid_volume = solid.volume();
                let center = solid.center();
                volume += solid_volume;
                weighted[0] += center.x * solid_volume;
                weighted[1] += center.y * solid_volume;
                weighted[2] += center.z * solid_volume;
            }
            if volume <= 0.0 {
                return Err(OpenCadError::validation(
                    "body has no volume; cannot compute inertia",
                ));
            }
            let com = [
                weighted[0] / volume,
                weighted[1] / volume,
                weighted[2] / volume,
            ];
            let d2 = com[0] * com[0] + com[1] * com[1] + com[2] * com[2];
            let mut tensor = [[0.0_f64; 3]; 3];
            for row in 0..3 {
                for column in 0..3 {
                    let identity = if row == column { 1.0 } else { 0.0 };
                    let shift = volume * (d2 * identity - com[row] * com[column]);
                    tensor[row][column] = (about_origin[row][column] - shift) * density_kg_per_m3;
                }
            }
            Ok(tensor)
        }
        #[cfg(not(feature = "occt"))]
        {
            let _ = (body, density_kg_per_m3);
            Err(OpenCadError::Other("OCCT backend disabled".into()))
        }
    }

    fn mass_properties(&self, body: &KernelBody, density_kg_per_m3: f64) -> Result<MassProperties> {
        #[cfg(feature = "occt")]
        {
            let store = self.store.borrow();
            let solids = collect_body_solids(&store, body.0)?;
            let thread = collect_body_member_ids(&store, body.0)?
                .iter()
                .any(|id| store.nominal_threads.contains_key(id));
            if thread {
                if !density_kg_per_m3.is_finite() || density_kg_per_m3 <= 0. {
                    return Err(OpenCadError::validation(
                        "thread density must be finite and positive",
                    ));
                }
                let mut volume = 0.;
                let mut area = 0.;
                let mut first = [0.; 3];
                for solid in &solids {
                    let mut bytes = Vec::new();
                    Solid::write_brep_text([solid], &mut bytes).map_err(map_occt_error)?;
                    let values = crate::ffi::native::nominal_thread_properties(&bytes)
                        .map_err(|e| OpenCadError::validation(e.to_string()))?;
                    if values.len() != 5 {
                        return Err(OpenCadError::validation(
                            "invalid measured thread properties",
                        ));
                    }
                    volume += values[0];
                    area += values[1];
                    for i in 0..3 {
                        first[i] += values[0] * values[i + 2];
                    }
                }
                let mass = volume * density_kg_per_m3;
                if !mass.is_finite() {
                    return Err(OpenCadError::validation("thread mass overflow"));
                }
                return Ok(MassProperties {
                    volume_m3: volume,
                    area_m2: area,
                    mass_kg: mass,
                    center_of_mass: first.map(|v| v / volume),
                });
            }

            let mut total_volume = 0.0;
            let mut total_area = 0.0;
            let mut total_mass = 0.0;
            let mut weighted_com = [0.0_f64; 3];

            for solid in solids {
                let volume = solid.volume();
                let area = solid.area();
                let center = solid.center();
                let mass = volume * density_kg_per_m3;
                total_volume += volume;
                total_area += area;
                total_mass += mass;
                weighted_com[0] += center.x * mass;
                weighted_com[1] += center.y * mass;
                weighted_com[2] += center.z * mass;
            }

            let center_of_mass = if total_mass > 0.0 {
                [
                    weighted_com[0] / total_mass,
                    weighted_com[1] / total_mass,
                    weighted_com[2] / total_mass,
                ]
            } else {
                [0.0, 0.0, 0.0]
            };

            Ok(MassProperties {
                volume_m3: total_volume,
                area_m2: total_area,
                mass_kg: total_mass,
                center_of_mass,
            })
        }
        #[cfg(not(feature = "occt"))]
        {
            let _ = (body, density_kg_per_m3);
            Err(OpenCadError::Other("OCCT backend disabled".into()))
        }
    }

    fn bounding_box(&self, body: &KernelBody) -> Result<BoundingBox> {
        #[cfg(feature = "occt")]
        {
            let store = self.store.borrow();
            let solids = collect_body_solids(&store, body.0)?;

            let mut merged: Option<BoundingBox> = None;
            for solid in solids {
                let thread = collect_body_member_ids(&store, body.0)?
                    .iter()
                    .any(|id| store.nominal_threads.contains_key(id));
                let next = if store.cubic_bodies.contains(&body.0) || thread {
                    let mut bytes = Vec::new();
                    Solid::write_brep_text([&solid], &mut bytes).map_err(map_occt_error)?;
                    let values = crate::ffi::native::tight_bounds(&bytes)
                        .map_err(|e| OpenCadError::validation(e.to_string()))?;
                    if values.len() != 6 {
                        return Err(OpenCadError::validation("invalid cubic bounds witness"));
                    }
                    BoundingBox {
                        min: [values[0], values[1], values[2]],
                        max: [values[3], values[4], values[5]],
                    }
                } else {
                    let bb = solid.bounding_box();
                    BoundingBox {
                        min: [bb[0].x, bb[0].y, bb[0].z],
                        max: [bb[1].x, bb[1].y, bb[1].z],
                    }
                };
                merged = Some(match merged {
                    None => next,
                    Some(current) => merge_bounding_boxes(current, next),
                });
            }

            merged.ok_or_else(|| OpenCadError::not_found(format!("body {}", body.0)))
        }
        #[cfg(not(feature = "occt"))]
        {
            let _ = body;
            Err(OpenCadError::Other("OCCT backend disabled".into()))
        }
    }

    fn assign_face_ref(
        &self,
        body: &KernelBody,
        kernel_face_id: u64,
        ref_id: TopoRefId,
    ) -> Result<()> {
        #[cfg(feature = "occt")]
        {
            if self.store.borrow().body(body.0).is_none() {
                return Err(OpenCadError::not_found(format!("body {}", body.0)));
            }
            let mesh = self.tessellate(body, &TessellationSettings::default())?;
            opencad_geometry::validate_kernel_face_on_mesh(&mesh, kernel_face_id)?;
            self.store.borrow_mut().tag_face_ref(
                body.0,
                kernel_face_id,
                ref_id.as_str().to_string(),
            );
            Ok(())
        }
        #[cfg(not(feature = "occt"))]
        {
            let _ = (body, kernel_face_id, ref_id);
            Err(OpenCadError::Other("OCCT backend disabled".into()))
        }
    }

    fn discover_body_edges(&self, body: &KernelBody) -> Result<Vec<EdgeRefDiscovery>> {
        #[cfg(feature = "occt")]
        {
            // Endpoint-chord discovery cannot assign honest roles/lengths to
            // a closed Bezier edge. Required semantic edge refs stay unbound.
            if self.store.borrow().cubic_bodies.contains(&body.0) {
                return Ok(Vec::new());
            }
            let solid = self
                .store
                .borrow()
                .body(body.0)
                .ok_or_else(|| OpenCadError::not_found(format!("body {}", body.0)))?
                .clone();
            Ok(discover_edges_from_solid(&solid))
        }
        #[cfg(not(feature = "occt"))]
        {
            let _ = body;
            Err(OpenCadError::Other("OCCT backend disabled".into()))
        }
    }

    fn edge_endpoints(&self, body: &KernelBody, kernel_edge_id: u64) -> Result<[[f64; 3]; 2]> {
        #[cfg(feature = "occt")]
        {
            let store = self.store.borrow();
            let solid = store
                .body(body.0)
                .ok_or_else(|| OpenCadError::not_found(format!("body {}", body.0)))?;
            let index = kernel_edge_id
                .checked_sub(1)
                .and_then(|id| usize::try_from(id).ok())
                .ok_or_else(|| OpenCadError::not_found(format!("edge {kernel_edge_id}")))?;
            let edge = solid
                .iter_edge()
                .nth(index)
                .ok_or_else(|| OpenCadError::not_found(format!("edge {kernel_edge_id}")))?;
            let start = edge.start_point();
            let end = edge.end_point();
            Ok([[start.x, start.y, start.z], [end.x, end.y, end.z]])
        }
        #[cfg(not(feature = "occt"))]
        {
            let _ = (body, kernel_edge_id);
            Err(OpenCadError::Other("OCCT backend disabled".into()))
        }
    }

    fn section_body(
        &self,
        body: &KernelBody,
        plane: &opencad_geometry::SectionPlane,
    ) -> Result<opencad_geometry::SectionGeometry> {
        plane.validate_crossing(&self.bounding_box(body)?)?;
        #[cfg(feature = "occt")]
        {
            let store = self.store.borrow();
            let solid = store
                .body(body.0)
                .ok_or_else(|| OpenCadError::not_found(format!("body {}", body.0)))?;
            let mut bytes = Vec::new();
            Solid::write_brep_text([solid], &mut bytes).map_err(map_occt_error)?;
            let data =
                crate::ffi::native::section_edges(&bytes, &[plane.origin_m, plane.normal].concat())
                    .map_err(|e| OpenCadError::validation(format!("section query: {e}")))?;
            if data.len() % 6 != 0 {
                return Err(OpenCadError::validation("invalid native section witness"));
            }
            opencad_geometry::polygonal_section(
                plane,
                data.chunks_exact(6)
                    .map(|p| [[p[0], p[1], p[2]], [p[3], p[4], p[5]]])
                    .collect(),
            )
        }
        #[cfg(not(feature = "occt"))]
        {
            Err(OpenCadError::validation("section query requires OCCT"))
        }
    }

    fn circular_edge_geometry(
        &self,
        body: &KernelBody,
        edge_id: u64,
    ) -> Result<opencad_geometry::CircularEdgeGeometry> {
        #[cfg(feature = "occt")]
        {
            let endpoints = self.edge_endpoints(body, edge_id)?;
            let store = self.store.borrow();
            let solid = store
                .body(body.0)
                .ok_or_else(|| OpenCadError::not_found(format!("body {}", body.0)))?;
            let mut bytes = Vec::new();
            Solid::write_brep_text([solid], &mut bytes).map_err(map_occt_error)?;
            let data = crate::ffi::native::circular_edge_geometry(&bytes, &endpoints.concat())
                .map_err(|e| OpenCadError::validation(format!("circular edge query: {e}")))?;
            if data.len() != 7 {
                return Err(OpenCadError::validation("invalid native circle witness"));
            }
            Ok(opencad_geometry::CircularEdgeGeometry {
                center_m: [data[0], data[1], data[2]],
                normal: [data[3], data[4], data[5]],
                radius_m: data[6],
            })
        }
        #[cfg(not(feature = "occt"))]
        {
            let _ = (body, edge_id);
            Err(OpenCadError::validation(
                "analytic circle query requires OCCT",
            ))
        }
    }

    fn straight_edge_endpoints(&self, body: &KernelBody, edge_id: u64) -> Result<[[f64; 3]; 2]> {
        let endpoints = self.edge_endpoints(body, edge_id)?;
        #[cfg(feature = "occt")]
        {
            let store = self.store.borrow();
            let solid = store
                .body(body.0)
                .ok_or_else(|| OpenCadError::not_found(format!("body {}", body.0)))?;
            let mut bytes = Vec::new();
            Solid::write_brep_text([solid], &mut bytes).map_err(map_occt_error)?;
            if !crate::ffi::native::is_straight_edge(&bytes, &endpoints.concat()).map_err(
                |error| OpenCadError::validation(format!("straight edge query: {error}")),
            )? {
                return Err(OpenCadError::validation(
                    "angular dimension requires a straight edge",
                ));
            }
        }
        Ok(endpoints)
    }

    fn flat_face_splits(&self, body: &KernelBody) -> Result<Vec<u64>> {
        #[cfg(feature = "occt")]
        {
            let store = self.store.borrow();
            let solid = store
                .body(body.0)
                .ok_or_else(|| OpenCadError::not_found(format!("body {}", body.0)))?;
            let faces: Vec<_> = solid
                .iter_face()
                .map(|face| {
                    let samples = boundary_samples(face);
                    let plane = sampled_plane(&samples);
                    (samples, plane)
                })
                .collect();
            let mut beside: std::collections::BTreeMap<u64, Vec<usize>> = Default::default();
            for (index, face) in solid.iter_face().enumerate() {
                for edge in face.iter_edge() {
                    beside.entry(edge.id()).or_default().push(index);
                }
            }
            Ok((1..)
                .zip(solid.iter_edge())
                .filter(
                    |(_, edge)| match beside.get(&edge.id()).map(Vec::as_slice) {
                        Some([a, b]) if a != b => {
                            let ((_, plane), (samples, other)) = (&faces[*a], &faces[*b]);
                            other.is_some() && plane.is_some_and(|plane| in_plane(samples, plane))
                        }
                        _ => false,
                    },
                )
                .map(|(id, _)| id)
                .collect())
        }
        #[cfg(not(feature = "occt"))]
        {
            let _ = body;
            Err(OpenCadError::Other("OCCT backend disabled".into()))
        }
    }

    fn fillet_edges(
        &self,
        body: KernelBody,
        radius_m: f64,
        selector: FilletEdgeSelector,
    ) -> Result<KernelBody> {
        #[cfg(feature = "occt")]
        {
            if radius_m <= 0.0 {
                return Err(OpenCadError::validation("fillet radius must be positive"));
            }

            let solid = self
                .store
                .borrow()
                .body(body.0)
                .ok_or_else(|| OpenCadError::not_found(format!("body {}", body.0)))?
                .clone();

            let edges = collect_edges(&solid, selector);
            if edges.is_empty() {
                return Err(OpenCadError::validation(
                    "fillet selector matched no edges on the body",
                ));
            }

            let input_faces = face_indices(&solid, 0)?;
            let filleted = solid
                .fillet_edges(radius_m, edges)
                .map_err(map_occt_error)?;
            let id = self
                .store
                .borrow_mut()
                .insert_derived(filleted, &input_faces);
            Ok(KernelBody::new(id))
        }
        #[cfg(not(feature = "occt"))]
        {
            let _ = (body, radius_m, selector);
            Err(OpenCadError::Other("OCCT backend disabled".into()))
        }
    }

    fn variable_fillet_edge(
        &self,
        body: KernelBody,
        start_radius_m: f64,
        end_radius_m: f64,
        selector: FilletEdgeSelector,
    ) -> Result<KernelBody> {
        opencad_geometry::kernel::validate_variable_fillet_radii(start_radius_m, end_radius_m)?;
        #[cfg(feature = "occt")]
        {
            let solid = self
                .store
                .borrow()
                .body(body.0)
                .ok_or_else(|| OpenCadError::not_found(format!("body {}", body.0)))?
                .clone();
            let selector = if let FilletEdgeSelector::EdgeRole { role } = selector {
                let candidates: Vec<_> = self
                    .discover_body_edges(&body)?
                    .into_iter()
                    .filter(|edge| edge.role == role)
                    .collect();
                if candidates.len() != 1 {
                    return Err(OpenCadError::validation(
                        "variable fillet edge role is missing or ambiguous",
                    ));
                }
                FilletEdgeSelector::KernelEdges {
                    kernel_edge_ids: vec![candidates[0].kernel_edge_id],
                }
            } else {
                selector
            };
            let edges = collect_edges(&solid, selector);
            if edges.len() != 1 {
                return Err(OpenCadError::validation(
                    "variable fillet requires exactly one selected edge",
                ));
            }
            let mut endpoints = [
                edges[0].start_point().to_array(),
                edges[0].end_point().to_array(),
            ];
            if endpoints[0].iter().zip(endpoints[1]).find_map(|(a, b)| {
                let ordering = a.total_cmp(&b);
                (ordering != std::cmp::Ordering::Equal).then_some(ordering)
            }) == Some(std::cmp::Ordering::Greater)
            {
                endpoints.swap(0, 1);
            }
            let mut bytes = Vec::new();
            let working = solid.scale(DVec3::ZERO, 1000.0);
            Solid::write_brep_text([&working], &mut bytes).map_err(map_occt_error)?;
            let result = crate::ffi::native::variable_fillet(
                &bytes,
                &endpoints
                    .concat()
                    .iter()
                    .map(|value| value * 1000.0)
                    .collect::<Vec<_>>(),
                start_radius_m * 1000.0,
                end_radius_m * 1000.0,
            )
            .map_err(|err| OpenCadError::validation(format!("variable fillet: {err}")))?;
            let mut solids =
                Solid::read_brep_text(&mut std::io::Cursor::new(result)).map_err(map_occt_error)?;
            if solids.len() != 1 {
                return Err(OpenCadError::validation(
                    "variable fillet must produce one solid",
                ));
            }
            // The opaque BREP transfer cannot preserve cadrum's pointer-based
            // history. Subsequent references use verified geometry provenance.
            Ok(KernelBody::new(
                self.store
                    .borrow_mut()
                    .insert_body(solids.remove(0).scale(DVec3::ZERO, 0.001)),
            ))
        }
        #[cfg(not(feature = "occt"))]
        {
            let _ = (body, selector);
            Err(OpenCadError::Other("OCCT backend disabled".into()))
        }
    }

    fn chamfer_edges(
        &self,
        body: KernelBody,
        distance_m: f64,
        selector: FilletEdgeSelector,
    ) -> Result<KernelBody> {
        #[cfg(feature = "occt")]
        {
            if distance_m <= 0.0 {
                return Err(OpenCadError::validation(
                    "chamfer distance must be positive",
                ));
            }

            let solid = self
                .store
                .borrow()
                .body(body.0)
                .ok_or_else(|| OpenCadError::not_found(format!("body {}", body.0)))?
                .clone();

            let edges = collect_edges(&solid, selector);
            if edges.is_empty() {
                return Err(OpenCadError::validation(
                    "chamfer selector matched no edges on the body",
                ));
            }

            let input_faces = face_indices(&solid, 0)?;
            let chamfered = solid
                .chamfer_edges(distance_m, edges)
                .map_err(map_occt_error)?;
            let id = self
                .store
                .borrow_mut()
                .insert_derived(chamfered, &input_faces);
            Ok(KernelBody::new(id))
        }
        #[cfg(not(feature = "occt"))]
        {
            let _ = (body, distance_m, selector);
            Err(OpenCadError::Other("OCCT backend disabled".into()))
        }
    }

    fn translate_body(&self, body: KernelBody, translation_m: [f64; 3]) -> Result<KernelBody> {
        #[cfg(feature = "occt")]
        {
            if self.store.borrow().ellipse_bodies.contains(&body.0)
                || self.store.borrow().revolve_bodies.contains(&body.0)
            {
                return self.transform_body(body, RigidTransform::from_translation(translation_m));
            }
            let thread = self
                .store
                .borrow()
                .nominal_threads
                .get(&body.0)
                .copied()
                .map(|g| g.transformed(RigidTransform::from_translation(translation_m)))
                .transpose()?;
            if self.store.borrow().cubic_bodies.contains(&body.0) {
                opencad_geometry::cubic_bezier::validate_rigid_transform(
                    RigidTransform::from_translation(translation_m),
                )?;
            }
            let solid = self
                .store
                .borrow()
                .body(body.0)
                .ok_or_else(|| OpenCadError::not_found(format!("body {}", body.0)))?
                .clone();
            let translated = solid.translate(DVec3::new(
                translation_m[0],
                translation_m[1],
                translation_m[2],
            ));
            let id = self.store.borrow_mut().insert_body(translated);
            if self.store.borrow().cubic_bodies.contains(&body.0) {
                self.store.borrow_mut().cubic_bodies.insert(id);
            }
            if let Some(g) = thread {
                self.store.borrow_mut().nominal_threads.insert(id, g);
            }
            Ok(KernelBody::new(id))
        }
        #[cfg(not(feature = "occt"))]
        {
            let _ = (body, translation_m);
            Err(OpenCadError::Other("OCCT backend disabled".into()))
        }
    }

    fn transform_body(&self, body: KernelBody, transform: RigidTransform) -> Result<KernelBody> {
        #[cfg(feature = "occt")]
        {
            if self.store.borrow().cubic_bodies.contains(&body.0) {
                opencad_geometry::cubic_bezier::validate_rigid_transform(transform)?;
            }
            let solids = collect_body_solids(&self.store.borrow(), body.0)?;
            let source_ids = collect_body_member_ids(&self.store.borrow(), body.0)?;
            if source_ids.iter().any(|id| {
                let store = self.store.borrow();
                store.circular_grid_bodies.contains(id)
                    || store.sector_bodies.contains(id)
                    || store.revolve_bodies.contains(id)
                    || store.ellipse_bodies.contains(id)
            }) {
                opencad_geometry::cubic_bezier::validate_rigid_transform(transform)?;
            }
            let threads: Vec<_> = source_ids
                .iter()
                .map(|id| {
                    self.store
                        .borrow()
                        .nominal_threads
                        .get(id)
                        .copied()
                        .map(|g| g.transformed(transform))
                        .transpose()
                })
                .collect::<Result<_>>()?;
            let mut members = Vec::with_capacity(solids.len());
            for ((mut transformed, thread), source_id) in
                solids.into_iter().zip(threads).zip(source_ids)
            {
                if !transform.is_identity_rotation() {
                    let (axis, angle) = rotation_matrix_to_axis_angle(transform.rotation);
                    if angle.abs() > 1e-12 {
                        transformed = transformed.rotate(DVec3::ZERO, axis, angle);
                    }
                }
                if !transform.is_identity_translation() {
                    transformed = transformed.translate(DVec3::new(
                        transform.translation_m[0],
                        transform.translation_m[1],
                        transform.translation_m[2],
                    ));
                }
                let cubic = self.store.borrow().cubic_bodies.contains(&body.0);
                let circular_grid = self
                    .store
                    .borrow()
                    .circular_grid_bodies
                    .contains(&source_id);
                let sector = self.store.borrow().sector_bodies.contains(&source_id);
                let revolve = self.store.borrow().revolve_bodies.contains(&source_id);
                let ellipse = self.store.borrow().ellipse_bodies.contains(&source_id);
                let id = self.store.borrow_mut().insert_body(transformed);
                if ellipse {
                    self.store.borrow_mut().ellipse_bodies.insert(id);
                }
                if sector {
                    self.store.borrow_mut().sector_bodies.insert(id);
                }
                if revolve {
                    self.store.borrow_mut().revolve_bodies.insert(id);
                }
                if circular_grid {
                    self.store.borrow_mut().circular_grid_bodies.insert(id);
                }
                if cubic {
                    self.store.borrow_mut().cubic_bodies.insert(id);
                }
                if let Some(g) = thread {
                    self.store.borrow_mut().nominal_threads.insert(id, g);
                }
                members.push(KernelBody::new(id));
            }
            self.make_compound(&members)
        }
        #[cfg(not(feature = "occt"))]
        {
            let _ = (body, transform);
            Err(OpenCadError::Other("OCCT backend disabled".into()))
        }
    }

    fn export_step(&self, body: &KernelBody) -> Result<Vec<u8>> {
        #[cfg(feature = "occt")]
        {
            let solids = collect_body_solids(&self.store.borrow(), body.0)?;
            // Kernel lengths are metres; STEP files are written in millimetres.
            let scaled: Vec<Solid> = solids
                .into_iter()
                .map(|solid| solid.scale(DVec3::ZERO, MILLIMETRES_PER_METRE))
                .collect();
            let mut bytes = Vec::new();
            Solid::write_step(scaled.iter(), &mut bytes).map_err(map_occt_error)?;
            Ok(crate::step::normalize_step_header(&bytes))
        }
        #[cfg(not(feature = "occt"))]
        {
            let _ = body;
            Err(OpenCadError::Other(
                "STEP export requires the occt feature".into(),
            ))
        }
    }

    fn import_step(&self, step: &[u8]) -> Result<KernelBody> {
        #[cfg(feature = "occt")]
        {
            let solids =
                Solid::read_step(&mut std::io::Cursor::new(step)).map_err(map_occt_error)?;
            if solids.is_empty() {
                return Err(OpenCadError::validation("STEP file contains no solids"));
            }
            let mut store = self.store.borrow_mut();
            let ids: Vec<u64> = solids
                .into_iter()
                .map(|solid| {
                    store.insert_body(solid.scale(DVec3::ZERO, 1.0 / MILLIMETRES_PER_METRE))
                })
                .collect();
            let id = if let [single] = ids.as_slice() {
                *single
            } else {
                store.insert_compound(ids)
            };
            Ok(KernelBody::new(id))
        }
        #[cfg(not(feature = "occt"))]
        {
            let _ = step;
            Err(OpenCadError::Other(
                "STEP import requires the occt feature".into(),
            ))
        }
    }

    fn import_circular_fillet_grid(
        &self,
        grid: &opencad_geometry::CircularFilletGridSolid,
    ) -> Result<KernelBody> {
        let body = self.import_triangle_solid(grid.solid())?;
        #[cfg(feature = "occt")]
        self.store.borrow_mut().circular_grid_bodies.insert(body.0);
        Ok(body)
    }

    fn import_triangle_solid(&self, solid: &opencad_geometry::TriangleSolid) -> Result<KernelBody> {
        #[cfg(feature = "occt")]
        {
            let bytes = crate::ffi::native::triangle_solid(
                &solid.vertices_m().concat(),
                &solid.triangles().concat(),
                solid.mass_properties(1.0)?.volume_m3,
            )
            .map_err(|err| OpenCadError::validation(format!("STL solid: {err}")))?;
            let mut solids =
                Solid::read_brep_text(&mut std::io::Cursor::new(bytes)).map_err(map_occt_error)?;
            if solids.len() != 1 {
                return Err(OpenCadError::validation("STL must produce one solid"));
            }
            Ok(KernelBody::new(
                self.store.borrow_mut().insert_body(solids.remove(0)),
            ))
        }
        #[cfg(not(feature = "occt"))]
        {
            let _ = solid;
            Err(OpenCadError::validation("STL solid import requires OCCT"))
        }
    }

    fn helix_sweep(&self, profile: &SolvedSketch, helix: &HelixSpec) -> Result<KernelBody> {
        if profile.ellipse.is_some() || profile.cubic_bezier.is_some() {
            return Err(OpenCadError::validation(
                "exact ellipse/cubic profiles currently support normal extrusion only",
            ));
        }
        helix.validate()?;
        #[cfg(feature = "occt")]
        {
            let profile_edges = sketch_to_edges(profile)?;
            let origin = DVec3::from_array(helix.axis_origin_m);
            let axis = DVec3::from_array(helix.axis_direction_m).normalize();
            // The helix runs through the profile centre: its radius and start
            // direction are the centre's offset from the axis.
            let centre = DVec3::from_array(profile_centre_m(profile)?);
            let along = (centre - origin).dot(axis);
            let radial = centre - origin - axis * along;
            let radius = radial.length();
            if radius <= HELIX_MIN_RADIUS_M {
                return Err(OpenCadError::validation(
                    "helical sweep profile must lie off the helix axis",
                ));
            }
            let spine = Edge::helix(radius, helix.pitch_m, helix.height_m, axis, radial / radius)
                .map_err(map_occt_error)?
                .translate(origin + axis * along);
            let solid = Solid::sweep(&profile_edges, [&spine], ProfileOrient::Torsion)
                .map_err(map_occt_error)?;
            let id = self.store.borrow_mut().insert_body(solid);
            Ok(KernelBody::new(id))
        }
        #[cfg(not(feature = "occt"))]
        {
            let _ = profile;
            Err(OpenCadError::Other("OCCT backend disabled".into()))
        }
    }

    fn sweep(&self, profile: &SolvedSketch, path: &SolvedSketch) -> Result<KernelBody> {
        if path.cubic_bezier.is_some() || path.ellipse.is_some() {
            return Err(OpenCadError::validation(
                "exact cubic/ellipse sweep paths are unsupported",
            ));
        }

        if profile.ellipse.is_some() || profile.cubic_bezier.is_some() {
            return Err(OpenCadError::validation(
                "exact ellipse/cubic profiles currently support normal extrusion only",
            ));
        }
        #[cfg(feature = "occt")]
        {
            let profile_edges = sketch_to_edges(profile)?;
            let path_edges = crate::convert::path_to_edges(path)?;
            let placement = path
                .placement
                .unwrap_or(opencad_geometry::SketchPlacement::global_xy());
            let up = DVec3::from_array(placement.extrude_direction_m());
            let solid = Solid::sweep(&profile_edges, &path_edges, ProfileOrient::Up(up))
                .map_err(map_occt_error)?;
            let id = self.store.borrow_mut().insert_body(solid);
            Ok(KernelBody::new(id))
        }
        #[cfg(not(feature = "occt"))]
        {
            let _ = (profile, path);
            Err(OpenCadError::Other("OCCT backend disabled".into()))
        }
    }

    fn loft(&self, sections: &[SolvedSketch]) -> Result<KernelBody> {
        if sections
            .iter()
            .any(|s| s.ellipse.is_some() || s.cubic_bezier.is_some())
        {
            return Err(OpenCadError::validation(
                "exact ellipse/cubic loft is unsupported",
            ));
        }
        #[cfg(feature = "occt")]
        {
            if sections.len() < 2 {
                return Err(OpenCadError::validation("loft needs at least two sections"));
            }
            let wires = sections
                .iter()
                .map(sketch_to_edges)
                .collect::<Result<Vec<_>>>()?;
            let solid = Solid::loft(wires.iter()).map_err(map_occt_error)?;
            let id = self.store.borrow_mut().insert_body(solid);
            Ok(KernelBody::new(id))
        }
        #[cfg(not(feature = "occt"))]
        {
            let _ = sections;
            Err(OpenCadError::Other("OCCT backend disabled".into()))
        }
    }

    fn shell_body(
        &self,
        body: KernelBody,
        thickness_m: f64,
        open_faces: &[FacePick],
    ) -> Result<KernelBody> {
        #[cfg(feature = "occt")]
        {
            if !thickness_m.is_finite() || thickness_m <= 0.0 {
                return Err(OpenCadError::validation("shell thickness must be positive"));
            }
            if open_faces.is_empty() {
                return Err(OpenCadError::validation(
                    "shell needs at least one open face",
                ));
            }
            // Shell a deep copy so the history maps one-to-one to indices.
            let solid = self
                .store
                .borrow()
                .body(body.0)
                .ok_or_else(|| OpenCadError::not_found(format!("body {}", body.0)))?
                .clone();
            let solid = &solid;
            // ADR-121: OCCT drops edges below about 1e-3 units, so shell a
            // millimetre copy. Copies keep the face order.
            let indices = face_indices(solid, 0)?;
            let working = solid.clone().scale(DVec3::ZERO, MILLIMETRES_PER_METRE);
            let input_faces = face_indices(&working, 0)?;
            let faces = open_faces
                .iter()
                .map(|pick| {
                    let index = indices[&pick_face(solid, pick)?.id()];
                    working
                        .iter_face()
                        .find(|face| input_faces[&face.id()] == index)
                        .ok_or_else(|| OpenCadError::Other("scaled body lost the open face".into()))
                })
                .collect::<Result<Vec<_>>>()?;
            // A negative thickness grows the wall inward, keeping the outer
            // faces (and the bounding box) in place.
            let shelled = working
                .shell(-thickness_m * MILLIMETRES_PER_METRE, faces)
                .map_err(map_occt_error)?;
            let history = derived_faces(&shelled, &input_faces);
            let shelled = shelled.scale(DVec3::ZERO, 1.0 / MILLIMETRES_PER_METRE);
            // OCCT can hand back the unchanged solid when the wall does not
            // fit (for example a wall thicker than half the part).  A real
            // shell always removes material, so require a relative volume
            // loss above SHELL_MIN_VOLUME_LOSS.
            let (before, after) = (solid.volume(), shelled.volume());
            if !(after.is_finite() && after > 0.0 && after < before * (1.0 - SHELL_MIN_VOLUME_LOSS))
            {
                return Err(OpenCadError::validation(format!(
                    "shell of {thickness_m} m did not hollow the body (volume {before} m^3 -> {after} m^3)"
                )));
            }
            let id = self
                .store
                .borrow_mut()
                .insert_with_history(shelled, history);
            Ok(KernelBody::new(id))
        }
        #[cfg(not(feature = "occt"))]
        {
            let _ = (body, thickness_m, open_faces);
            Err(OpenCadError::Other("OCCT backend disabled".into()))
        }
    }

    fn make_compound(&self, bodies: &[KernelBody]) -> Result<KernelBody> {
        if bodies.is_empty() {
            return Err(OpenCadError::validation(
                "compound requires at least one body",
            ));
        }
        if bodies.len() == 1 {
            return Ok(bodies[0].clone());
        }

        #[cfg(feature = "occt")]
        {
            let store = self.store.borrow();
            let mut member_ids = Vec::new();
            for body in bodies {
                let members = collect_body_member_ids(&store, body.0)?;
                if member_ids.len().saturating_add(members.len()) > 100_000 {
                    return Err(OpenCadError::validation("compound member budget exceeded"));
                }
                member_ids.extend(members);
            }
            let cubic = member_ids.iter().any(|id| store.cubic_bodies.contains(id));
            drop(store);
            let compound_id = self.store.borrow_mut().insert_compound(member_ids.clone());
            if cubic {
                self.store.borrow_mut().cubic_bodies.insert(compound_id);
            }
            Ok(KernelBody::new(compound_id))
        }
        #[cfg(not(feature = "occt"))]
        {
            let id = bodies
                .iter()
                .fold(0_u64, |acc, body| acc.wrapping_add(body.0))
                .max(1);
            Ok(KernelBody::new(id))
        }
    }

    fn rotate_body(
        &self,
        body: KernelBody,
        axis_origin_m: [f64; 3],
        axis_direction_m: [f64; 3],
        angle_rad: f64,
    ) -> Result<KernelBody> {
        #[cfg(feature = "occt")]
        {
            if self.store.borrow().nominal_threads.contains_key(&body.0) {
                return Err(OpenCadError::validation(
                    "nominal threads require the proper transform_body gateway",
                ));
            }
            let solid = self
                .store
                .borrow()
                .body(body.0)
                .ok_or_else(|| OpenCadError::not_found(format!("body {}", body.0)))?
                .clone();
            let axis_direction = DVec3::new(
                axis_direction_m[0],
                axis_direction_m[1],
                axis_direction_m[2],
            );
            let axis_origin = DVec3::new(axis_origin_m[0], axis_origin_m[1], axis_origin_m[2]);
            let rotated = solid.rotate(axis_origin, axis_direction, angle_rad);
            let id = self.store.borrow_mut().insert_body(rotated);
            if self.store.borrow().cubic_bodies.contains(&body.0) {
                self.store.borrow_mut().cubic_bodies.insert(id);
            }
            Ok(KernelBody::new(id))
        }
        #[cfg(not(feature = "occt"))]
        {
            let _ = (body, axis_origin_m, axis_direction_m, angle_rad);
            Err(OpenCadError::Other("OCCT backend disabled".into()))
        }
    }

    fn mirror_body(
        &self,
        body: KernelBody,
        plane_origin_m: [f64; 3],
        plane_normal_m: [f64; 3],
    ) -> Result<KernelBody> {
        #[cfg(feature = "occt")]
        {
            if self.store.borrow().nominal_threads.contains_key(&body.0) {
                return Err(OpenCadError::validation(
                    "nominal threads require the proper transform_body gateway",
                ));
            }
            let solid = self
                .store
                .borrow()
                .body(body.0)
                .ok_or_else(|| OpenCadError::not_found(format!("body {}", body.0)))?
                .clone();
            let plane_origin = DVec3::new(plane_origin_m[0], plane_origin_m[1], plane_origin_m[2]);
            let plane_normal = DVec3::new(plane_normal_m[0], plane_normal_m[1], plane_normal_m[2]);
            let mirrored = solid.mirror(plane_origin, plane_normal);
            let id = self.store.borrow_mut().insert_body(mirrored);
            if self.store.borrow().cubic_bodies.contains(&body.0) {
                self.store.borrow_mut().cubic_bodies.insert(id);
            }
            Ok(KernelBody::new(id))
        }
        #[cfg(not(feature = "occt"))]
        {
            let _ = (body, plane_origin_m, plane_normal_m);
            Err(OpenCadError::Other("OCCT backend disabled".into()))
        }
    }
}

#[cfg(all(test, feature = "occt"))]
mod tests {
    use super::*;
    use opencad_core::Length;

    fn rectangle_sketch() -> SolvedSketch {
        SolvedSketch {
            profile_ref: "sketch:base/profile:outer".into(),
            points: vec![[0.0, 0.0], [0.08, 0.0], [0.08, 0.06], [0.0, 0.06]],
            closed: true,
            ellipse: None,
            cubic_bezier: None,
            circle: None,
            segments: Vec::new(),
            placement: None,
        }
    }

    #[test]
    fn occt_extrude_plate_volume() {
        let kernel = OcctGeometryKernel::new();
        let wire = kernel
            .make_wire_from_sketch(&rectangle_sketch())
            .expect("wire");
        let body = kernel
            .extrude(
                wire,
                ExtrudeExtent::Distance {
                    length: Length::from_meters(0.006),
                },
                ExtrudeOperation::NewBody,
                None,
                [0.0, 0.0, 1.0],
            )
            .expect("extrude");

        let mass = kernel.mass_properties(&body, 2700.0).expect("mass");
        let expected_volume = 0.08 * 0.06 * 0.006;
        assert!((mass.volume_m3 - expected_volume).abs() < 1e-9);
        assert!(mass.mass_kg > 0.0);
    }

    #[test]
    fn occt_intersection_volume_handles_empty_overlap_and_coincident() {
        let kernel = OcctGeometryKernel::new();
        let plate = |kernel: &OcctGeometryKernel| {
            let wire = kernel
                .make_wire_from_sketch(&rectangle_sketch())
                .expect("wire");
            kernel
                .extrude(
                    wire,
                    ExtrudeExtent::Distance {
                        length: Length::from_meters(0.006),
                    },
                    ExtrudeOperation::NewBody,
                    None,
                    [0.0, 0.0, 1.0],
                )
                .expect("extrude")
        };

        let a = plate(&kernel);
        let volume_a = kernel.mass_properties(&a, 1.0).expect("mass").volume_m3;

        // Coincident solids are a positive common volume, not an error.
        let coincident = kernel.intersection_volume(&a, &a).expect("coincident");
        assert!(
            (coincident - volume_a).abs() < 1e-12,
            "coincident {coincident} vs {volume_a}"
        );

        // Disjoint solids have exactly zero common volume and must not error.
        let far = kernel
            .translate_body(plate(&kernel), [1.0, 0.0, 0.0])
            .expect("translate");
        assert_eq!(kernel.intersection_volume(&a, &far).expect("empty"), 0.0);

        // Partial overlap equals the intersection volume.
        let shifted = kernel
            .translate_body(plate(&kernel), [0.04, 0.0, 0.0])
            .expect("translate");
        let overlap = kernel.intersection_volume(&a, &shifted).expect("overlap");
        let expected = 0.04 * 0.06 * 0.006;
        assert!(
            (overlap - expected).abs() < 1e-12,
            "overlap {overlap} vs {expected}"
        );
    }

    #[test]
    fn occt_boolean_pieces_returns_none_one_or_several_solids() {
        let kernel = OcctGeometryKernel::new();
        let volumes = |lhs: &KernelBody, rhs: &KernelBody, op| -> Vec<f64> {
            kernel
                .boolean_pieces(lhs, rhs, op)
                .expect("pieces")
                .iter()
                .map(|piece| kernel.mass_properties(piece, 1.0).expect("mass").volume_m3)
                .collect()
        };
        let plate = box_body(&kernel);
        let whole = kernel.mass_properties(&plate, 1.0).expect("mass").volume_m3;

        // Nothing is left of a body minus itself.
        assert!(volumes(&plate, &plate, BooleanOp::Subtract).is_empty());

        // A copy moved 40 mm leaves one strip; strip and overlap fill the plate.
        let shifted = kernel
            .translate_body(box_body(&kernel), [0.04, 0.0, 0.0])
            .expect("translate");
        let strip = volumes(&plate, &shifted, BooleanOp::Subtract);
        let common = volumes(&plate, &shifted, BooleanOp::Intersect);
        assert_eq!((strip.len(), common.len()), (1, 1));
        assert!((strip[0] + common[0] - whole).abs() < 1e-12);

        // Two disjoint copies stay two pieces, where `boolean` would refuse.
        let far = kernel
            .translate_body(box_body(&kernel), [1.0, 0.0, 0.0])
            .expect("translate");
        let apart = volumes(&plate, &far, BooleanOp::Union);
        assert_eq!(apart.len(), 2);
        assert!((apart.iter().sum::<f64>() - 2.0 * whole).abs() < 1e-12);
    }

    fn box_body(kernel: &OcctGeometryKernel) -> KernelBody {
        let wire = kernel
            .make_wire_from_sketch(&rectangle_sketch())
            .expect("wire");
        kernel
            .extrude(
                wire,
                ExtrudeExtent::Distance {
                    length: Length::from_meters(0.006),
                },
                ExtrudeOperation::NewBody,
                None,
                [0.0, 0.0, 1.0],
            )
            .expect("extrude")
    }

    #[test]
    fn occt_nested_compound_rigid_transform_preserves_analytic_members_and_source() {
        let kernel = OcctGeometryKernel::new();
        let a = box_body(&kernel);
        let b = kernel
            .translate_body(box_body(&kernel), [0.1, 0., 0.])
            .expect("translate");
        let c = kernel
            .translate_body(box_body(&kernel), [0.2, 0., 0.])
            .expect("translate");
        let pair = kernel.make_compound(&[a, b]).expect("pair");
        let body = kernel.make_compound(&[pair, c]).expect("nested");
        let expected = 3. * 0.08 * 0.06 * 0.006;
        let before = kernel.mass_properties(&body, 1.).expect("volume");
        assert!((before.volume_m3 - expected).abs() < 1e-12);
        let moved = kernel
            .transform_body(
                body.clone(),
                RigidTransform {
                    translation_m: [1., 2., 3.],
                    rotation: [[0., -1., 0.], [1., 0., 0.], [0., 0., 1.]],
                },
            )
            .expect("compound pose");
        let bbox = kernel.bounding_box(&moved).expect("bbox");
        for (actual, wanted) in bbox
            .min
            .into_iter()
            .zip([0.94, 2., 3.])
            .chain(bbox.max.into_iter().zip([1., 2.28, 3.006]))
        {
            // OCCT's bounding box includes its 1e-7 m tolerance gap.
            assert!(
                (actual - wanted).abs() < 2e-7,
                "compound bound {actual} vs {wanted}"
            );
        }
        assert!(
            (kernel
                .mass_properties(&moved, 1.)
                .expect("moved volume")
                .volume_m3
                - expected)
                .abs()
                < 1e-12
        );
        assert!(
            (kernel
                .mass_properties(&body, 1.)
                .expect("source unchanged")
                .volume_m3
                - before.volume_m3)
                .abs()
                < 1e-12
        );
        assert_eq!(
            kernel
                .tessellate(&moved, &TessellationSettings::default())
                .expect("all members")
                .triangle_count(),
            36
        );
    }

    #[test]
    fn occt_compound_unknown_handles_cycles_and_member_budget_fail_closed() {
        let kernel = OcctGeometryKernel::new();
        let body = box_body(&kernel);
        assert!(kernel
            .make_compound(&[body.clone(), KernelBody(u64::MAX)])
            .is_err());
        let mut store = kernel.store.borrow_mut();
        let cycle = store.alloc_id();
        store.compound_members.insert(cycle, vec![cycle]);
        assert!(collect_body_member_ids(&store, cycle).is_err());
        let huge = store.insert_compound(vec![body.0; 100_001]);
        assert!(collect_body_member_ids(&store, huge).is_err());
    }

    /// A box's tensor about its centre of mass is `m(b² + c²)/12` per axis,
    /// wherever the box sits.
    #[test]
    fn occt_inertia_about_com_matches_a_box_anywhere() {
        let kernel = OcctGeometryKernel::new();
        let density = 2700.0;
        let (width, depth, height) = (0.08, 0.06, 0.006);
        for offset in [[0.0, 0.0, 0.0], [0.5, -0.2, 0.1]] {
            let body = kernel
                .translate_body(box_body(&kernel), offset)
                .expect("translate");
            let mass = kernel
                .mass_properties(&body, density)
                .expect("mass")
                .mass_kg;
            let tensor = kernel.inertia_about_com(&body, density).expect("inertia");
            let expected = [
                mass * (depth * depth + height * height) / 12.0,
                mass * (width * width + height * height) / 12.0,
                mass * (width * width + depth * depth) / 12.0,
            ];
            for axis in 0..3 {
                let relative = (tensor[axis][axis] - expected[axis]).abs() / expected[axis];
                assert!(relative < 1e-9, "axis {axis}: {tensor:?} vs {expected:?}");
                for other in 0..3 {
                    if other != axis {
                        assert!(tensor[axis][other].abs() < 1e-12 * mass, "{tensor:?}");
                    }
                }
            }
        }
    }

    /// ADR-018: a prism's top and bottom faces share one TShape, yet their
    /// kernel IDs differ because IDs are enumeration indices.
    #[test]
    fn occt_face_ids_are_distinct_enumeration_indices() {
        let kernel = OcctGeometryKernel::new();
        let body = box_body(&kernel);
        let mesh = kernel
            .tessellate(&body, &TessellationSettings::default())
            .expect("mesh");
        let ids: std::collections::BTreeSet<u64> = mesh.triangle_face_ids.iter().copied().collect();
        assert_eq!(ids, (1..=6).collect());
    }

    /// Every face of the box selects its own four perimeter edges.
    #[test]
    fn occt_face_perimeter_selects_the_indexed_face() {
        let kernel = OcctGeometryKernel::new();
        let body = box_body(&kernel);
        let solid = kernel.store.borrow().body(body.0).expect("body").clone();
        let mut perimeters = std::collections::BTreeSet::new();
        for kernel_face_id in 1..=6 {
            let edges = collect_edges(&solid, FilletEdgeSelector::FacePerimeter { kernel_face_id });
            assert_eq!(edges.len(), 4, "face {kernel_face_id}");
            let mut ids: Vec<u64> = edges.iter().map(|edge| edge.id()).collect();
            ids.sort_unstable();
            perimeters.insert(ids);
        }
        assert_eq!(perimeters.len(), 6, "each face has a different perimeter");
        assert!(collect_edges(
            &solid,
            FilletEdgeSelector::FacePerimeter { kernel_face_id: 7 }
        )
        .is_empty());
    }

    /// ADR-020: a circle profile is one exact circular edge, so a cylinder
    /// has the analytic volume π·r²·h.
    #[test]
    fn occt_circle_profiles_are_exact() {
        let kernel = OcctGeometryKernel::new();
        let (radius, height) = (0.005, 0.006);
        let wire = kernel
            .make_wire_from_sketch(&SolvedSketch {
                profile_ref: "sketch:pin/profile:outer".into(),
                points: vec![[0.0, 0.0], [0.01, 0.0], [0.0, 0.01]],
                closed: true,
                ellipse: None,
                cubic_bezier: None,
                circle: Some(opencad_geometry::SolvedCircle {
                    center_m: [0.02, 0.03],
                    radius_m: radius,
                }),
                segments: Vec::new(),
                placement: None,
            })
            .expect("wire");
        let body = kernel
            .extrude(
                wire,
                ExtrudeExtent::Distance {
                    length: Length::from_meters(height),
                },
                ExtrudeOperation::NewBody,
                None,
                [0.0, 0.0, 1.0],
            )
            .expect("extrude");
        let volume = kernel.mass_properties(&body, 1.0).expect("mass").volume_m3;
        let expected = std::f64::consts::PI * radius * radius * height;
        assert!((volume - expected).abs() < 1e-12, "{volume} vs {expected}");
        let bounds = kernel.bounding_box(&body).expect("bounds");
        assert!((bounds.min[0] - 0.015).abs() < 1e-6 && (bounds.max[1] - 0.035).abs() < 1e-6);
    }

    #[test]
    fn occt_tessellate_produces_mesh() {
        let kernel = OcctGeometryKernel::new();
        let wire = kernel
            .make_wire_from_sketch(&rectangle_sketch())
            .expect("wire");
        let body = kernel
            .extrude(
                wire,
                ExtrudeExtent::Distance {
                    length: Length::from_meters(0.006),
                },
                ExtrudeOperation::NewBody,
                None,
                [0.0, 0.0, 1.0],
            )
            .expect("extrude");
        let mesh = kernel
            .tessellate(&body, &TessellationSettings::default())
            .expect("mesh");
        assert!(mesh.triangle_count() > 0);
        assert!(mesh.has_triangle_face_ids());
        assert!(mesh.triangle_face_ids.iter().any(|&id| id > 0));
        let distinct_faces: std::collections::BTreeSet<_> =
            mesh.triangle_face_ids.iter().copied().collect();
        assert!(distinct_faces.len() > 1, "expected multiple B-Rep faces");
    }

    #[test]
    fn occt_fillet_produces_face_derivation_history() {
        let kernel = OcctGeometryKernel::new();
        let wire = kernel
            .make_wire_from_sketch(&rectangle_sketch())
            .expect("wire");
        let body = kernel
            .extrude(
                wire,
                ExtrudeExtent::Distance {
                    length: Length::from_meters(0.006),
                },
                ExtrudeOperation::NewBody,
                None,
                [0.0, 0.0, 1.0],
            )
            .expect("extrude");

        let filleted = kernel
            .fillet_edges(body, 0.001, FilletEdgeSelector::TopPerimeter)
            .expect("fillet");
        let history = kernel.face_derivation_history(&filleted);
        assert!(!history.is_empty());
        assert!(history.iter().any(|(post, src)| post != src));
    }

    #[test]
    fn occt_fillet_top_edges_reduces_volume() {
        let kernel = OcctGeometryKernel::new();
        let wire = kernel
            .make_wire_from_sketch(&rectangle_sketch())
            .expect("wire");
        let body = kernel
            .extrude(
                wire,
                ExtrudeExtent::Distance {
                    length: Length::from_meters(0.006),
                },
                ExtrudeOperation::NewBody,
                None,
                [0.0, 0.0, 1.0],
            )
            .expect("extrude");

        let before = kernel.mass_properties(&body, 2700.0).expect("before");
        let filleted = kernel
            .fillet_edges(body, 0.001, FilletEdgeSelector::TopPerimeter)
            .expect("fillet");
        let after = kernel.mass_properties(&filleted, 2700.0).expect("after");

        assert!(
            after.volume_m3 < before.volume_m3,
            "fillet should reduce volume: {} vs {}",
            after.volume_m3,
            before.volume_m3
        );
    }

    #[test]
    fn occt_chamfer_top_edges_reduces_volume() {
        let kernel = OcctGeometryKernel::new();
        let wire = kernel
            .make_wire_from_sketch(&rectangle_sketch())
            .expect("wire");
        let body = kernel
            .extrude(
                wire,
                ExtrudeExtent::Distance {
                    length: Length::from_meters(0.006),
                },
                ExtrudeOperation::NewBody,
                None,
                [0.0, 0.0, 1.0],
            )
            .expect("extrude");

        let before = kernel.mass_properties(&body, 2700.0).expect("before");
        let chamfered = kernel
            .chamfer_edges(body, 0.0005, FilletEdgeSelector::TopPerimeter)
            .expect("chamfer");
        let after = kernel.mass_properties(&chamfered, 2700.0).expect("after");

        assert!(
            after.volume_m3 < before.volume_m3,
            "chamfer should reduce volume: {} vs {}",
            after.volume_m3,
            before.volume_m3
        );
    }

    #[test]
    fn occt_translate_body_offsets_solid() {
        let kernel = OcctGeometryKernel::new();
        let wire = kernel
            .make_wire_from_sketch(&rectangle_sketch())
            .expect("wire");
        let body = kernel
            .extrude(
                wire,
                ExtrudeExtent::Distance {
                    length: Length::from_meters(0.006),
                },
                ExtrudeOperation::NewBody,
                None,
                [0.0, 0.0, 1.0],
            )
            .expect("extrude");
        let translated = kernel
            .translate_body(body, [0.1, 0.0, 0.0])
            .expect("translate");
        let mass = kernel.mass_properties(&translated, 2700.0).expect("mass");
        assert!(mass.volume_m3 > 0.0);
    }

    #[test]
    fn occt_transform_body_rotates_and_translates_bbox() {
        use opencad_geometry::RigidTransform;

        let kernel = OcctGeometryKernel::new();
        let wire = kernel
            .make_wire_from_sketch(&rectangle_sketch())
            .expect("wire");
        let body = kernel
            .extrude(
                wire,
                ExtrudeExtent::Distance {
                    length: Length::from_meters(0.006),
                },
                ExtrudeOperation::NewBody,
                None,
                [0.0, 0.0, 1.0],
            )
            .expect("extrude");

        let before = kernel.bounding_box(&body).expect("before bbox");
        let transform = RigidTransform {
            translation_m: [0.1, 0.0, 0.0],
            rotation: [[0.0, -1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]],
        };
        let transformed = kernel.transform_body(body, transform).expect("transform");
        let after = kernel.bounding_box(&transformed).expect("after bbox");

        const BBOX_TOLERANCE_M: f64 = 1e-3;
        assert!((after.min[0] - (0.1 - before.max[1])).abs() < BBOX_TOLERANCE_M);
        assert!((after.max[0] - (0.1 - before.min[1])).abs() < BBOX_TOLERANCE_M);
        assert!((after.min[1] - before.min[0]).abs() < BBOX_TOLERANCE_M);
        assert!((after.max[1] - before.max[0]).abs() < BBOX_TOLERANCE_M);
    }

    #[test]
    fn occt_rotate_body_preserves_volume() {
        let kernel = OcctGeometryKernel::new();
        let wire = kernel
            .make_wire_from_sketch(&rectangle_sketch())
            .expect("wire");
        let body = kernel
            .extrude(
                wire,
                ExtrudeExtent::Distance {
                    length: Length::from_meters(0.006),
                },
                ExtrudeOperation::NewBody,
                None,
                [0.0, 0.0, 1.0],
            )
            .expect("extrude");
        let before = kernel.mass_properties(&body, 2700.0).expect("before");
        let rotated = kernel
            .rotate_body(
                body,
                [0.04, 0.03, 0.0],
                [0.0, 0.0, 1.0],
                std::f64::consts::FRAC_PI_2,
            )
            .expect("rotate");
        let after = kernel.mass_properties(&rotated, 2700.0).expect("after");
        assert!(
            (after.volume_m3 - before.volume_m3).abs() < 1e-9,
            "rotation should preserve volume: {} vs {}",
            after.volume_m3,
            before.volume_m3
        );
    }

    #[test]
    fn occt_mirror_body_preserves_volume() {
        let kernel = OcctGeometryKernel::new();
        let wire = kernel
            .make_wire_from_sketch(&rectangle_sketch())
            .expect("wire");
        let body = kernel
            .extrude(
                wire,
                ExtrudeExtent::Distance {
                    length: Length::from_meters(0.006),
                },
                ExtrudeOperation::NewBody,
                None,
                [0.0, 0.0, 1.0],
            )
            .expect("extrude");
        let before = kernel.mass_properties(&body, 2700.0).expect("before");
        let mirrored = kernel
            .mirror_body(body, [0.04, 0.0, 0.0], [1.0, 0.0, 0.0])
            .expect("mirror");
        let after = kernel.mass_properties(&mirrored, 2700.0).expect("after");
        assert!(
            (after.volume_m3 - before.volume_m3).abs() < 1e-9,
            "mirror should preserve volume: {} vs {}",
            after.volume_m3,
            before.volume_m3
        );
    }
}
