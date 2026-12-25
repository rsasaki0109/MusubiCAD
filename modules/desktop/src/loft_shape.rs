//! ADR-123: independent prediction of the solid that smooth lofts produce.
//!
//! OCCT passes one polynomial surface, in the loft direction, through up to nine
//! section curves. Its parameters are the root-sum-square distances between
//! matching control points. Nothing here reads the lofted body.
use opencad_core::{OpenCadError, Result};
use opencad_feature::{sketch_bridge::placement_from_workplane, PartModel};
use opencad_geometry::{ProfileSegment, SketchPlacement, SolvedSketch};
use opencad_sketch::workplane::Workplane;

/// Directions closer than this (rad) are parallel.
const PARALLEL_TOLERANCE: f64 = 1e-6;
/// Every section and the climb must keep at least this share of its smallest
/// given value between sections.
const MIN_SHARE: f64 = 1e-3;
const SAMPLES: usize = 512;
/// Allowed difference in volume, relative to the predicted volume.
const SHAPE_TOLERANCE: f64 = 1e-6;
/// OCCT's polynomial circles were measured up to 1.5 nm off their radius.
const CIRCLE_TOLERANCE_M: f64 = 5e-9;

/// OCCT writes a full circle as one 12-point polynomial curve. These are the
/// first six points for a unit circle; the others mirror them in the X axis.
const CIRCLE_POLES: [[f64; 2]; 6] = [
    [1., 0.],
    [1., 0.571_198_664_289],
    [0.641_182_487_456, 1.142_384_383_95],
    [-0.077_196_935_788, 1.463_148_777_863],
    [-0.954_807_222_055, 1.282_073_188_58],
    [-1.609_177_611_965, 0.528_728_065_34],
];

type Point = [f64; 3];

fn dot(a: Point, b: Point) -> f64 {
    (0..3).map(|i| a[i] * b[i]).sum()
}

fn minus(a: Point, b: Point) -> Point {
    std::array::from_fn(|i| a[i] - b[i])
}

fn cross(a: Point, b: Point) -> Point {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

/// Right-handed axes of the first section of a group, through the origin.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Frame([Point; 3]);

impl Frame {
    pub fn new(plane: &SketchPlacement) -> Self {
        Self([
            plane.x_axis_m,
            plane.y_axis_m,
            cross(plane.x_axis_m, plane.y_axis_m),
        ])
    }

    pub fn normal(&self) -> Point {
        self.0[2]
    }

    fn local(&self, p: Point) -> Point {
        self.0.map(|axis| dot(axis, p))
    }

    fn world(&self, p: Point) -> Point {
        std::array::from_fn(|i| (0..3).map(|k| self.0[k][i] * p[k]).sum())
    }
}

/// A section outline in world coordinates.
#[derive(Debug, Clone)]
pub(crate) enum Outline {
    Circle { center: Point, radius: f64 },
    Polygon(Vec<Point>),
}

#[derive(Debug, Clone)]
pub(crate) struct Section {
    pub plane: SketchPlacement,
    pub outline: Outline,
}

/// Global, custom and datum planes. Face planes would depend on a body.
fn placement(model: &PartModel, workplane: &Workplane) -> Option<SketchPlacement> {
    use opencad_feature::datum::DatumGeometry;
    match workplane {
        Workplane::FaceRef { .. } => None,
        Workplane::DatumPlane { feature_id } => {
            match model.outputs.get(feature_id)?.datum.as_ref()? {
                DatumGeometry::Plane { workplane } => placement_from_workplane(workplane).ok(),
                _ => None,
            }
        }
        other => placement_from_workplane(other).ok(),
    }
}

impl Section {
    /// A full circle or a convex polygon with straight sides.
    pub fn new(model: &PartModel, workplane: &Workplane, profile: &SolvedSketch) -> Option<Self> {
        let plane = placement(model, workplane)?;
        if profile.ellipse.is_some() || profile.cubic_bezier.is_some() {
            return None;
        }
        let outline = if let Some(circle) = &profile.circle {
            Outline::Circle {
                center: plane.map_point(circle.center_m[0], circle.center_m[1]),
                radius: circle.radius_m,
            }
        } else {
            if profile
                .segments
                .iter()
                .any(|s| !matches!(s, ProfileSegment::Line { .. }))
            {
                return None;
            }
            let n = profile.points.len();
            let turn = |i: usize| {
                let [a, b, c] = [0, 1, 2].map(|k| profile.points[(i + k) % n]);
                let (u, v) = ([b[0] - a[0], b[1] - a[1]], [c[0] - b[0], c[1] - b[1]]);
                (u[0] * v[1] - u[1] * v[0]) / (u[0].hypot(u[1]) * v[0].hypot(v[1]))
            };
            let area: f64 = (0..n)
                .map(|i| (profile.points[i], profile.points[(i + 1) % n]))
                .map(|(a, b)| a[0] * b[1] - a[1] * b[0])
                .sum();
            if n < 3 || !(0..n).all(|i| turn(i) * area.signum() > PARALLEL_TOLERANCE) {
                return None;
            }
            Outline::Polygon(
                profile
                    .points
                    .iter()
                    .map(|p| plane.map_point(p[0], p[1]))
                    .collect(),
            )
        };
        Some(Self { plane, outline })
    }

    /// Middle of the corners, or the circle's centre.
    pub fn center(&self) -> Point {
        match &self.outline {
            Outline::Circle { center, .. } => *center,
            Outline::Polygon(p) => {
                std::array::from_fn(|i| p.iter().map(|q| q[i]).sum::<f64>() / p.len() as f64)
            }
        }
    }

    pub fn height(&self, frame: &Frame) -> f64 {
        dot(frame.normal(), self.plane.origin_m)
    }

    /// Corners in the frame, counterclockwise about its normal.
    fn corners(&self, frame: &Frame) -> Option<Vec<Point>> {
        let Outline::Polygon(points) = &self.outline else {
            return None;
        };
        let mut local: Vec<Point> = points.iter().map(|p| frame.local(*p)).collect();
        let n = local.len();
        let area: f64 = (0..n).map(|i| cross(local[i], local[(i + 1) % n])[2]).sum();
        if area < 0. {
            local.reverse();
        }
        Some(local)
    }

    /// The other section's corners in the order that makes all sides parallel.
    fn matched(&self, other: &Self, frame: &Frame) -> Option<Vec<Point>> {
        let (a, b) = (self.corners(frame)?, other.corners(frame)?);
        let n = a.len();
        let side = |p: &[Point], i: usize| {
            let d = minus(p[(i + 1) % n], p[i % n]);
            d.map(|v| v / dot(d, d).sqrt())
        };
        if b.len() != n {
            return None;
        }
        (0..n)
            .find(|shift| {
                (0..n).all(|i| {
                    let (u, v) = (side(&a, i), side(&b, i + shift));
                    dot(u, v) > 0. && cross(u, v)[2].abs() < PARALLEL_TOLERANCE
                })
            })
            .map(|shift| (0..n).map(|i| b[(i + shift) % n]).collect())
    }

    /// Parallel planes and the same outline type, with parallel sides.
    pub fn joins(&self, other: &Self) -> bool {
        let frame = Frame::new(&self.plane);
        let normal = Frame::new(&other.plane).normal();
        if 1. - dot(frame.normal(), normal).abs() > PARALLEL_TOLERANCE.powi(2) {
            return false;
        }
        match (&self.outline, &other.outline) {
            (Outline::Circle { .. }, Outline::Circle { .. }) => true,
            _ => self.matched(other, &frame).is_some(),
        }
    }
}

pub(crate) struct Predicted {
    pub volume: f64,
    pub moment: Point,
    /// Volume by which a correct kernel solid may differ.
    pub slack: f64,
}

/// Values and derivatives at `t` of the polynomials that are 1 at one parameter
/// and 0 at the others.
fn basis(params: &[f64], t: f64) -> Vec<(f64, f64)> {
    (0..params.len())
        .map(|i| {
            params.iter().enumerate().filter(|(j, _)| *j != i).fold(
                (1., 0.),
                |(value, slope), (_, p)| {
                    let width = params[i] - p;
                    let factor = (t - p) / width;
                    (value * factor, slope * factor + value / width)
                },
            )
        })
        .collect()
}

fn blend(points: &[Point], weights: impl Iterator<Item = f64>) -> Point {
    let mut sum = [0.; 3];
    for (point, weight) in points.iter().zip(weights) {
        for (s, p) in sum.iter_mut().zip(point) {
            *s += p * weight;
        }
    }
    sum
}

/// Ten-point Gauss-Legendre nodes and weights on 0..1, exact to degree 19.
fn gauss() -> Vec<(f64, f64)> {
    const N: usize = 10;
    (0..N)
        .map(|i| {
            let mut x = (std::f64::consts::PI * (i as f64 + 0.75) / (N as f64 + 0.5)).cos();
            let mut slope = 1.;
            for _ in 0..20 {
                let (mut last, mut value) = (1., x);
                for k in 2..=N {
                    let k = k as f64;
                    (last, value) = (value, ((2. * k - 1.) * x * value - (k - 1.) * last) / k);
                }
                slope = N as f64 * (x * value - last) / (x * x - 1.);
                x -= value / slope;
            }
            ((x + 1.) / 2., 1. / ((1. - x * x) * slope * slope))
        })
        .collect()
}

/// Predict the loft through `sections`. For polygons OCCT counts one corner
/// twice in its distances, so there is one candidate per corner.
pub(crate) fn predict(sections: &[&Section]) -> Result<Vec<Predicted>> {
    let refuse = |message: &str| {
        Err(OpenCadError::validation(format!(
            "loft creation: {message}"
        )))
    };
    let (Some(first), Some(last)) = (sections.first(), sections.last()) else {
        return refuse("needs at least two sections");
    };
    let mut frame = Frame::new(&first.plane);
    if last.height(&frame) < first.height(&frame) {
        let [x, y, z] = frame.0;
        frame = Frame([y, x, z.map(|v| -v)]);
    }
    let heights: Vec<f64> = sections.iter().map(|s| s.height(&frame)).collect();
    if heights
        .windows(2)
        .any(|h| h[1] - h[0] <= opencad_geometry::POSITION_TOLERANCE_M * 10.)
    {
        return refuse(
            "sections must be in order along their common direction, each on its own plane",
        );
    }
    // Rows of matching control points; polygons use their corners.
    let mut rows = Vec::new();
    let mut circles = Vec::new();
    for section in sections {
        if !first.joins(section) {
            return refuse(
                "sections must be parallel and all circles, or polygons with parallel sides",
            );
        }
        if let Outline::Circle { center, radius } = &section.outline {
            let center = frame.local(*center);
            circles.push([center[0], center[1], *radius]);
            rows.push(
                CIRCLE_POLES
                    .iter()
                    .flat_map(|[x, y]| [[*x, *y], [*x, -y]])
                    .map(|[x, y]| [center[0] + x * radius, center[1] + y * radius, center[2]])
                    .collect(),
            );
        } else {
            rows.push(
                first.matched(section, &frame).ok_or_else(|| {
                    OpenCadError::validation("loft creation: corners do not match")
                })?,
            );
        }
    }
    let squares: Vec<Vec<f64>> = rows
        .windows(2)
        .map(|pair| {
            pair[0]
                .iter()
                .zip(&pair[1])
                .map(|(a, b)| minus(*b, *a))
                .map(|d| dot(d, d))
                .collect()
        })
        .collect();
    // Two sections have fixed parameters; circles count each point once.
    let doubled: Vec<Option<usize>> = if !circles.is_empty() || sections.len() == 2 {
        vec![None]
    } else {
        (0..rows[0].len()).map(Some).collect()
    };
    let mut found = Vec::new();
    for corner in doubled {
        let steps: Vec<f64> = squares
            .iter()
            .map(|row| (row.iter().sum::<f64>() + corner.map_or(0., |i| row[i])).sqrt())
            .collect();
        let total: f64 = steps.iter().sum();
        let mut params = vec![0.];
        for step in &steps {
            params.push(params[params.len() - 1] + step / total);
        }
        if let Some(predicted) = integrate(&params, &heights, &rows, &circles, &frame) {
            found.push(predicted);
        }
    }
    if found.is_empty() {
        return refuse("the smooth surface through these sections would fold or pinch; change their order, spacing or sizes");
    }
    Ok(found)
}

fn integrate(
    params: &[f64],
    heights: &[f64],
    rows: &[Vec<Point>],
    circles: &[Point],
    frame: &Frame,
) -> Option<Predicted> {
    let corners = if circles.is_empty() { rows[0].len() } else { 0 };
    let column = |i: usize| -> Vec<Point> { rows.iter().map(|row| row[i % row.len()]).collect() };
    let columns: Vec<Vec<Point>> = (0..corners).map(column).collect();
    // The solid must climb steadily, and no side or radius may vanish.
    let climb = heights
        .windows(2)
        .zip(params.windows(2))
        .map(|(h, p)| (h[1] - h[0]) / (p[1] - p[0]))
        .fold(f64::INFINITY, f64::min);
    let sides: Vec<(Vec<f64>, f64)> = if circles.is_empty() {
        (0..corners)
            .map(|i| {
                let lengths: Vec<f64> = rows
                    .iter()
                    .map(|row| minus(row[(i + 1) % corners], row[i]))
                    .map(|d| dot(d, d).sqrt())
                    .collect();
                lengths
            })
            .collect()
    } else {
        vec![circles.iter().map(|c| c[2]).collect()]
    }
    .into_iter()
    .map(|lengths: Vec<f64>| {
        let least = lengths.iter().copied().fold(f64::INFINITY, f64::min);
        (lengths, least)
    })
    .collect();
    for k in 0..=SAMPLES {
        let weights = basis(params, k as f64 / SAMPLES as f64);
        let rise: f64 = weights.iter().zip(heights).map(|(w, h)| w.1 * h).sum();
        let thin = sides.iter().any(|(lengths, least)| {
            let length: f64 = weights.iter().zip(lengths).map(|(w, l)| w.0 * l).sum();
            length <= least * MIN_SHARE
        });
        if rise <= climb * MIN_SHARE || thin {
            return None;
        }
    }
    let (mut volume, mut moment) = (0., [0.; 3]);
    for (t, weight) in gauss() {
        let weights = basis(params, t);
        let at = |points: &[Point]| blend(points, weights.iter().map(|w| w.0));
        let height: f64 = weights.iter().zip(heights).map(|(w, h)| w.0 * h).sum();
        let rise: f64 = weights.iter().zip(heights).map(|(w, h)| w.1 * h).sum();
        // Area and first moment of the outline at this height.
        let (mut area, mut mx, mut my) = (0., 0., 0.);
        if circles.is_empty() {
            let outline: Vec<Point> = columns.iter().map(|c| at(c)).collect();
            for i in 0..corners {
                let (a, b) = (outline[i], outline[(i + 1) % corners]);
                let twice = a[0] * b[1] - a[1] * b[0];
                area += twice / 2.;
                mx += twice * (a[0] + b[0]) / 6.;
                my += twice * (a[1] + b[1]) / 6.;
            }
        } else {
            let [x, y, r] = at(circles);
            area = std::f64::consts::PI * r * r;
            (mx, my) = (area * x, area * y);
        }
        let slice = weight * rise;
        volume += slice * area;
        for (m, v) in moment.iter_mut().zip([mx, my, area * height]) {
            *m += slice * v;
        }
    }
    let least = circles.iter().map(|c| c[2]).fold(f64::INFINITY, f64::min);
    Some(Predicted {
        slack: volume * (SHAPE_TOLERANCE + 2. * CIRCLE_TOLERANCE_M / least),
        volume,
        moment: frame.world(moment),
    })
}
