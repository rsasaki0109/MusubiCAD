//! Shape of a section swept along lines and arcs (ADR-125, ADR-126): which sweeps
//! are sound, and their exact volume and first moment.
//!
//! The path plane has the coordinates (x, y). A section point keeps its distance
//! `a` to the left of the path and its distance `b` from the path plane. Nothing
//! here reads the swept body.
use crate::{ProfileSegment, SketchPlacement, SolvedSketch};
use opencad_core::{OpenCadError, Result};
use std::f64::consts::{PI, TAU};

type Point = [f64; 2];

/// Largest angle (rad) between a section and the plane across the path.
const SQUARE_TOLERANCE: f64 = 1e-6;
/// Largest angle (rad) between touching path pieces that still counts as smooth.
/// Coordinates rounded to a micrometre stay below it on ordinary bends, and the
/// kernel then loses about a millionth of the volume at most.
const SMOOTH_TOLERANCE: f64 = 1e-4;
/// Largest gap (m) between the path and the section's plane.
const REACH_TOLERANCE_M: f64 = 1e-6;
const DISTANCE_TOLERANCE_M: f64 = 1e-8;
/// The tightest side of a bend keeps at least this share of the bend radius.
const MIN_BEND_SHARE: f64 = 1e-3;
/// Gauss intervals for each boundary arc of a section.
const ARC_PARTS: usize = 16;

fn invalid(message: &str) -> OpenCadError {
    OpenCadError::validation(format!("sweep: {message}"))
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    (0..3).map(|i| a[i] * b[i]).sum()
}

fn apart(a: Point, b: Point) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

#[derive(Debug, Clone, Copy)]
enum Piece {
    Line {
        from: Point,
        to: Point,
    },
    /// `turn` is positive counterclockwise.
    Arc {
        center: Point,
        radius: f64,
        start: f64,
        turn: f64,
    },
}

impl Piece {
    fn arc(a: Point, m: Point, b: Point) -> Option<Self> {
        let (u, v) = ([m[0] - a[0], m[1] - a[1]], [b[0] - a[0], b[1] - a[1]]);
        let d = 2. * (u[0] * v[1] - u[1] * v[0]);
        let (uu, vv) = (u[0] * u[0] + u[1] * u[1], v[0] * v[0] + v[1] * v[1]);
        let offset = [(v[1] * uu - u[1] * vv) / d, (u[0] * vv - v[0] * uu) / d];
        let radius = offset[0].hypot(offset[1]);
        let start = (-offset[1]).atan2(-offset[0]);
        let end = (v[1] - offset[1]).atan2(v[0] - offset[0]);
        let turn = if d > 0. {
            (end - start).rem_euclid(TAU)
        } else {
            -(start - end).rem_euclid(TAU)
        };
        (radius.is_finite() && radius > 0. && turn != 0.).then_some(Self::Arc {
            center: [a[0] + offset[0], a[1] + offset[1]],
            radius,
            start,
            turn,
        })
    }

    fn new(segment: &ProfileSegment, map: impl Fn(Point) -> Point) -> Option<Self> {
        match *segment {
            ProfileSegment::Line { start_m, end_m } => {
                let (from, to) = (map(start_m), map(end_m));
                (apart(from, to) > 0.).then_some(Self::Line { from, to })
            }
            ProfileSegment::Arc {
                start_m,
                mid_m,
                end_m,
            } => Self::arc(map(start_m), map(mid_m), map(end_m)),
        }
    }

    /// Point and unit direction at share `t` of the piece.
    fn at(&self, t: f64) -> (Point, Point) {
        match *self {
            Self::Line { from, to } => {
                let length = apart(from, to);
                let d = [to[0] - from[0], to[1] - from[1]];
                (
                    [from[0] + d[0] * t, from[1] + d[1] * t],
                    [d[0] / length, d[1] / length],
                )
            }
            Self::Arc {
                center,
                radius,
                start,
                turn,
            } => {
                let (sin, cos) = (start + turn * t).sin_cos();
                (
                    [center[0] + radius * cos, center[1] + radius * sin],
                    [-sin * turn.signum(), cos * turn.signum()],
                )
            }
        }
    }

    fn length(&self) -> f64 {
        match *self {
            Self::Line { from, to } => apart(from, to),
            Self::Arc { radius, turn, .. } => radius * turn.abs(),
        }
    }

    /// The same piece moved `a` to its left.
    fn offset(&self, a: f64) -> Self {
        match *self {
            Self::Line { from, to } => {
                let [x, y] = self.at(0.).1;
                let side = |p: Point| [p[0] - y * a, p[1] + x * a];
                Self::Line {
                    from: side(from),
                    to: side(to),
                }
            }
            Self::Arc {
                center,
                radius,
                start,
                turn,
            } => Self::Arc {
                center,
                radius: radius - turn.signum() * a,
                start,
                turn,
            },
        }
    }

    fn distance(&self, p: Point) -> f64 {
        let ends = apart(p, self.at(0.).0).min(apart(p, self.at(1.).0));
        match *self {
            Self::Line { from, to } => {
                let d = [to[0] - from[0], to[1] - from[1]];
                let t = ((p[0] - from[0]) * d[0] + (p[1] - from[1]) * d[1])
                    / (d[0] * d[0] + d[1] * d[1]);
                apart(p, self.at(t.clamp(0., 1.)).0)
            }
            Self::Arc {
                center,
                radius,
                start,
                turn,
            } => {
                let angle = (p[1] - center[1]).atan2(p[0] - center[0]);
                let along = ((angle - start) * turn.signum()).rem_euclid(TAU);
                if along <= turn.abs() {
                    (apart(p, center) - radius).abs().min(ends)
                } else {
                    ends
                }
            }
        }
    }

    /// Points where the full lines or circles meet, including near misses.
    fn crossings(&self, other: &Self) -> Vec<Point> {
        match (*self, *other) {
            (Self::Line { from: p, .. }, Self::Line { from: q, .. }) => {
                let (u, v) = (self.at(0.).1, other.at(0.).1);
                let sine = u[0] * v[1] - u[1] * v[0];
                if sine.abs() < 1e-12 {
                    return Vec::new();
                }
                let t = ((q[0] - p[0]) * v[1] - (q[1] - p[1]) * v[0]) / sine;
                vec![[p[0] + u[0] * t, p[1] + u[1] * t]]
            }
            (Self::Line { from, .. }, Self::Arc { center, radius, .. }) => {
                let u = self.at(0.).1;
                let w = [center[0] - from[0], center[1] - from[1]];
                let t = w[0] * u[0] + w[1] * u[1];
                let foot = [from[0] + u[0] * t, from[1] + u[1] * t];
                let gap = apart(foot, center);
                if gap > radius + DISTANCE_TOLERANCE_M {
                    return Vec::new();
                }
                let half = (radius * radius - gap * gap).max(0.).sqrt();
                [half, -half]
                    .map(|h| [foot[0] + u[0] * h, foot[1] + u[1] * h])
                    .to_vec()
            }
            (Self::Arc { .. }, Self::Line { .. }) => other.crossings(self),
            (
                Self::Arc {
                    center: c, radius, ..
                },
                Self::Arc {
                    center: d,
                    radius: s,
                    ..
                },
            ) => {
                let gap = apart(c, d);
                if gap < DISTANCE_TOLERANCE_M
                    || gap > radius + s + DISTANCE_TOLERANCE_M
                    || gap < (radius - s).abs() - DISTANCE_TOLERANCE_M
                {
                    return Vec::new();
                }
                let u = [(d[0] - c[0]) / gap, (d[1] - c[1]) / gap];
                let along = (gap * gap + radius * radius - s * s) / (2. * gap);
                let half = (radius * radius - along * along).max(0.).sqrt();
                [half, -half]
                    .map(|h| {
                        [
                            c[0] + u[0] * along - u[1] * h,
                            c[1] + u[1] * along + u[0] * h,
                        ]
                    })
                    .to_vec()
            }
        }
    }

    /// Ends, and the points of an arc furthest along or against `slope`.
    fn extremes(&self, slope: Point) -> Vec<Point> {
        let mut points = vec![self.at(0.).0, self.at(1.).0];
        if let Self::Arc { center, radius, .. } = *self {
            let size = slope[0].hypot(slope[1]);
            if size > SQUARE_TOLERANCE {
                points.extend(
                    [radius / size, -radius / size]
                        .map(|k| [center[0] + slope[0] * k, center[1] + slope[1] * k])
                        .into_iter()
                        .filter(|p| self.distance(*p) <= DISTANCE_TOLERANCE_M),
                );
            }
        }
        points
    }

    /// Points, with directions, where the piece may cross a plane at a right
    /// angle. `slope` is the plane normal's part in the path plane and `height`
    /// the height of the piece's start above the plane.
    fn level_points(&self, slope: Point, height: f64) -> Vec<(Point, Point)> {
        let shares = match *self {
            Self::Line { from, to } => {
                let rise = (to[0] - from[0]) * slope[0] + (to[1] - from[1]) * slope[1];
                vec![(-height / rise).clamp(0., 1.)]
            }
            Self::Arc { start, turn, .. } => {
                // The radius lies in the plane, at a right angle to its normal.
                let level = slope[0].atan2(-slope[1]);
                [level, level + PI]
                    .map(|angle| ((angle - start) * turn.signum()).rem_euclid(TAU))
                    .into_iter()
                    .flat_map(|along| [along, along - TAU])
                    .map(|along| along / turn.abs())
                    .filter(|t| (-1e-6..=1. + 1e-6).contains(t))
                    .map(|t| t.clamp(0., 1.))
                    .collect()
            }
        };
        shares
            .into_iter()
            .filter(|t| t.is_finite())
            .map(|t| self.at(t))
            .collect()
    }

    fn touches(&self, other: &Self) -> bool {
        // Shared ends also cover pieces that lie on the same line or circle.
        self.crossings(other)
            .into_iter()
            .chain([self.at(0.).0, self.at(1.).0, other.at(0.).0, other.at(1.).0])
            .any(|p| {
                self.distance(p) <= DISTANCE_TOLERANCE_M
                    && other.distance(p) <= DISTANCE_TOLERANCE_M
            })
    }

    /// Consecutive smooth pieces meet again only by going round one circle.
    /// A closed ring may go round exactly once.
    fn laps(&self, next: &Self, closed: bool) -> bool {
        match (*self, *next) {
            (
                Self::Arc {
                    center: c,
                    radius: r,
                    turn,
                    ..
                },
                Self::Arc {
                    center: d,
                    radius: s,
                    turn: more,
                    ..
                },
            ) => {
                turn * more > 0.
                    && apart(c, d) + (r - s).abs() <= r * SMOOTH_TOLERANCE
                    && if closed {
                        ((turn + more).abs() - TAU) * r > DISTANCE_TOLERANCE_M
                    } else {
                        ((turn + more).abs() - TAU) * r >= -DISTANCE_TOLERANCE_M
                    }
            }
            _ => false,
        }
    }
}

/// Ten-point Gauss-Legendre nodes and weights on 0..1, exact to degree 19.
pub fn gauss_legendre() -> Vec<(f64, f64)> {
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

/// Integrals over the section of 1, a, b, a*a and a*b, and the range of `a`.
#[derive(Debug, Clone)]
struct SectionIntegrals {
    area: f64,
    a: f64,
    b: f64,
    aa: f64,
    ab: f64,
    range: [f64; 2],
}

impl SectionIntegrals {
    /// `outline` is a closed loop in (a, b).
    fn new(outline: &[Piece]) -> Self {
        let nodes = gauss_legendre();
        let mut sums = [0.; 5];
        let mut range = [f64::INFINITY, f64::NEG_INFINITY];
        let mut widen = |a: f64| range = [range[0].min(a), range[1].max(a)];
        for piece in outline {
            let parts = match *piece {
                Piece::Line { .. } => 1,
                Piece::Arc { center, radius, .. } => {
                    for a in [center[0] - radius, center[0] + radius] {
                        if piece.distance([a, center[1]]) <= DISTANCE_TOLERANCE_M {
                            widen(a);
                        }
                    }
                    ARC_PARTS
                }
            };
            widen(piece.at(0.).0[0]);
            for (part, (node, weight)) in
                (0..parts).flat_map(|p| nodes.iter().map(move |n| (p, *n)))
            {
                let ([a, b], [_, db]) = piece.at((part as f64 + node) / parts as f64);
                let step = weight / parts as f64 * piece.length() * db;
                // Green's theorem: the integral of f is the loop integral of
                // its antiderivative in a, times db.
                for (sum, value) in
                    sums.iter_mut()
                        .zip([a, a * a / 2., a * b, a * a * a / 3., a * a * b / 2.])
                {
                    *sum += value * step;
                }
            }
        }
        let sign = sums[0].signum();
        let [area, a, b, aa, ab] = sums.map(|s| s * sign);
        Self {
            area,
            a,
            b,
            aa,
            ab,
            range,
        }
    }
}

/// The section's boundary with its points mapped by `local`.
fn outline(section: &SolvedSketch, local: impl Fn(Point) -> Point) -> Option<Vec<Piece>> {
    if let Some(circle) = &section.circle {
        let ([x, y], r) = (circle.center_m, circle.radius_m);
        let [east, north, west, south] =
            [[x + r, y], [x, y + r], [x - r, y], [x, y - r]].map(&local);
        return Some(vec![
            Piece::arc(east, north, west)?,
            Piece::arc(west, south, east)?,
        ]);
    }
    if !section.segments.is_empty() {
        return section
            .segments
            .iter()
            .map(|s| Piece::new(s, &local))
            .collect();
    }
    let points = &section.points;
    (points.len() > 2).then(|| {
        (0..points.len())
            .map(|i| Piece::Line {
                from: local(points[i]),
                to: local(points[(i + 1) % points.len()]),
            })
            .collect()
    })
}

/// The circle's centre, or the mean of the corners.
fn middle(section: &SolvedSketch) -> Point {
    if let Some(circle) = &section.circle {
        return circle.center_m;
    }
    let n = section.points.len().max(1) as f64;
    let sum = |i: usize| section.points.iter().map(|p| p[i]).sum::<f64>() / n;
    [sum(0), sum(1)]
}

/// A section and the path it follows.
#[derive(Debug, Clone)]
pub struct SweepShape {
    plane: SketchPlacement,
    path: Vec<Piece>,
    closed: bool,
    /// Whether the path only comes near the section's plane.
    apart: bool,
    /// Whether an open path starts on the section's plane at a right angle.
    starts_square: bool,
    /// Known when the section stands square on the path.
    section: Option<SectionIntegrals>,
}

impl SweepShape {
    pub fn new(section: &SolvedSketch, path: &SolvedSketch) -> Result<Self> {
        if [section, path]
            .iter()
            .any(|s| s.ellipse.is_some() || s.cubic_bezier.is_some())
        {
            return Err(invalid("exact ellipse/cubic curves are unsupported"));
        }
        let plane = path.placement.unwrap_or(SketchPlacement::global_xy());
        let across = section.placement.unwrap_or(SketchPlacement::global_xy());
        let pieces = path
            .segments
            .iter()
            .map(|s| Piece::new(s, |p| p))
            .collect::<Option<Vec<_>>>()
            .filter(|pieces| !pieces.is_empty())
            .ok_or_else(|| invalid("the path has no segments, or one without length"))?;
        let facing = across.extrude_direction_m();
        // Height of a path point above the section's plane.
        let height = |p: Point| {
            let q = plane.map_point(p[0], p[1]);
            dot(std::array::from_fn(|i| q[i] - across.origin_m[i]), facing)
        };
        let slope = [plane.x_axis_m, plane.y_axis_m].map(|axis| dot(axis, facing));
        let mut heights = [f64::INFINITY, f64::NEG_INFINITY];
        for piece in &pieces {
            for p in piece.extremes(slope) {
                heights = [heights[0].min(height(p)), heights[1].max(height(p))];
            }
        }
        let square = |along: Point| {
            let forward: [f64; 3] = std::array::from_fn(|i| {
                plane.x_axis_m[i] * along[0] + plane.y_axis_m[i] * along[1]
            });
            dot(across.x_axis_m, forward).abs() <= SQUARE_TOLERANCE
                && dot(across.y_axis_m, forward).abs() <= SQUARE_TOLERANCE
        };
        let (start, along) = pieces[0].at(0.);
        let starts_square =
            !path.closed && square(along) && height(start).abs() <= DISTANCE_TOLERANCE_M;
        let position = if starts_square {
            Some((start, along))
        } else {
            // Like the kernel, use the place nearest to the section.
            let middle = middle(section);
            let middle = across.map_point(middle[0], middle[1]);
            let gap = |p: Point| {
                let q = plane.map_point(p[0], p[1]);
                (0..3).map(|i| (q[i] - middle[i]).powi(2)).sum::<f64>()
            };
            pieces
                .iter()
                .flat_map(|piece| piece.level_points(slope, height(piece.at(0.).0)))
                .filter(|(p, along)| square(*along) && height(*p).abs() <= REACH_TOLERANCE_M)
                .min_by(|(p, _), (q, _)| gap(*p).total_cmp(&gap(*q)))
        };
        let section = position
            .map(|(start, along)| {
                let origin = plane.map_point(start[0], start[1]);
                let left: [f64; 3] = std::array::from_fn(|i| {
                    plane.y_axis_m[i] * along[0] - plane.x_axis_m[i] * along[1]
                });
                let normal = plane.extrude_direction_m();
                outline(section, |p| {
                    let q = across.map_point(p[0], p[1]);
                    let d = std::array::from_fn(|i| q[i] - origin[i]);
                    [dot(d, left), dot(d, normal)]
                })
                .map(|loop_| SectionIntegrals::new(&loop_))
                .ok_or_else(|| invalid("the section has a segment without length"))
            })
            .transpose()?;
        Ok(Self {
            plane,
            path: pieces,
            closed: path.closed,
            apart: heights[0] > REACH_TOLERANCE_M || heights[1] < -REACH_TOLERANCE_M,
            starts_square,
            section,
        })
    }

    pub fn starts_square(&self) -> bool {
        self.starts_square
    }

    pub fn length_m(&self) -> f64 {
        self.path.iter().map(Piece::length).sum()
    }

    pub fn ends_m(&self) -> [[f64; 3]; 2] {
        let (first, last) = (&self.path[0], &self.path[self.path.len() - 1]);
        [first.at(0.).0, last.at(1.).0].map(|p| self.plane.map_point(p[0], p[1]))
    }

    /// Refuse shapes that the kernel would build wrongly without an error.
    ///
    /// Bends and overlaps are judged only for sections square to the path.
    pub fn check(&self) -> Result<()> {
        let n = self.path.len();
        let joints = if self.closed { n } else { n - 1 };
        for i in 0..joints {
            let (u, v) = (self.path[i].at(1.).1, self.path[(i + 1) % n].at(0.).1);
            let turn = (u[0] * v[1] - u[1] * v[0]).atan2(u[0] * v[0] + u[1] * v[1]);
            if turn.abs() > SMOOTH_TOLERANCE {
                return Err(invalid(
                    "the path has a sharp corner; round it with an arc that continues both sides smoothly",
                ));
            }
        }
        if self.apart {
            return Err(invalid(
                "the path does not reach the section's plane; start the path on the section",
            ));
        }
        let Some(section) = &self.section else {
            return Ok(());
        };
        let [low, high] = section.range;
        for piece in &self.path {
            let Piece::Arc { radius, .. } = piece else {
                continue;
            };
            for a in [low, high] {
                if let Piece::Arc { radius: side, .. } = piece.offset(a) {
                    if side <= radius * MIN_BEND_SHARE {
                        return Err(invalid(
                            "a bend is too tight for this section and would fold; use a larger bend radius",
                        ));
                    }
                }
            }
        }
        // The sides, with both end caps of an open path, must never meet.
        let side = |a: f64| self.path.iter().map(move |p| p.offset(a));
        let loops: Vec<Vec<Piece>> = if self.closed {
            vec![side(high).collect(), side(low).collect()]
        } else {
            let cap = |piece: &Piece, t: f64| Piece::Line {
                from: piece.offset(high).at(t).0,
                to: piece.offset(low).at(t).0,
            };
            vec![side(high)
                .chain([cap(&self.path[n - 1], 1.)])
                .chain(side(low).rev())
                .chain([cap(&self.path[0], 0.)])
                .collect()]
        };
        let alone = |pieces: &[Piece]| {
            let count = pieces.len();
            (0..count).all(|i| {
                (i + 1..count).all(|j| {
                    if j == i + 1 || (i == 0 && j == count - 1) {
                        !pieces[i].laps(&pieces[j], self.closed)
                    } else {
                        !pieces[i].touches(&pieces[j])
                    }
                })
            })
        };
        let separate = match loops.as_slice() {
            [left, right] => left.iter().all(|p| right.iter().all(|q| !p.touches(q))),
            _ => true,
        };
        if !separate || !loops.iter().all(|pieces| alone(pieces)) {
            return Err(invalid(
                "the sweep would run into itself; keep the path further apart or use a smaller section",
            ));
        }
        Ok(())
    }

    /// Exact volume (m^3) and first moment (m^4) of a sound sweep whose section
    /// stands square on the path, by Pappus' theorem on every piece.
    pub fn volume_and_moment(&self) -> Result<(f64, [f64; 3])> {
        self.check()?;
        let s = self
            .section
            .as_ref()
            .ok_or_else(|| invalid("the section is not square to the path"))?;
        let mut volume = 0.;
        // Along x, y and the path plane's normal.
        let mut sum = [0.; 3];
        for piece in &self.path {
            match *piece {
                Piece::Line { .. } => {
                    let (length, ([x, y], [dx, dy])) = (piece.length(), piece.at(0.5));
                    volume += s.area * length;
                    sum[0] += length * (s.area * x - s.a * dy);
                    sum[1] += length * (s.area * y + s.a * dx);
                    sum[2] += length * s.b;
                }
                Piece::Arc {
                    center,
                    radius,
                    start,
                    turn,
                } => {
                    let side = turn.signum();
                    let part = turn.abs() * (radius * s.area - side * s.a);
                    let squares = radius * radius * s.area - 2. * radius * side * s.a + s.aa;
                    let (sin, cos) = (start + turn / 2.).sin_cos();
                    let chord = 2. * (turn.abs() / 2.).sin();
                    volume += part;
                    sum[0] += center[0] * part + squares * chord * cos;
                    sum[1] += center[1] * part + squares * chord * sin;
                    sum[2] += turn.abs() * (radius * s.b - side * s.ab);
                }
            }
        }
        let normal = self.plane.extrude_direction_m();
        let moment = std::array::from_fn(|i| {
            self.plane.origin_m[i] * volume
                + self.plane.x_axis_m[i] * sum[0]
                + self.plane.y_axis_m[i] * sum[1]
                + normal[i] * sum[2]
        });
        Ok((volume, moment))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const UP: Piece = Piece::Line {
        from: [0., 0.],
        to: [0., 30.],
    };

    fn segment(piece: &Piece) -> ProfileSegment {
        let [start_m, mid_m, end_m] = [0., 0.5, 1.].map(|t| piece.at(t).0);
        match piece {
            Piece::Line { .. } => ProfileSegment::Line { start_m, end_m },
            Piece::Arc { .. } => ProfileSegment::Arc {
                start_m,
                mid_m,
                end_m,
            },
        }
    }

    fn sketch(
        points: Vec<Point>,
        path: &[Piece],
        closed: bool,
        at: SketchPlacement,
    ) -> SolvedSketch {
        SolvedSketch {
            profile_ref: "sketch".into(),
            points,
            closed,
            circle: None,
            ellipse: None,
            cubic_bezier: None,
            segments: path.iter().map(segment).collect(),
            placement: Some(at),
        }
    }

    /// Across the y axis at the height `y`; its x axis is the path plane's.
    fn across(y: f64) -> SketchPlacement {
        SketchPlacement {
            origin_m: [0., y, 0.],
            x_axis_m: [1., 0., 0.],
            y_axis_m: [0., 0., 1.],
        }
    }

    fn placed(
        path: Vec<Piece>,
        closed: bool,
        middle: f64,
        half: f64,
        at: SketchPlacement,
    ) -> SweepShape {
        let corners = [[-half, -1.], [half, -1.], [half, 1.], [-half, 1.]];
        let points = corners.map(|[x, y]| [x + middle, y]).to_vec();
        let path = sketch(vec![], &path, closed, SketchPlacement::global_xy());
        SweepShape::new(&sketch(points, &[], true, at), &path).unwrap()
    }

    fn sweep(path: Vec<Piece>, half: f64) -> SweepShape {
        let start = path[0].at(0.).0;
        placed(path, false, start[0], half, across(start[1]))
    }

    fn arc(center: Point, radius: f64, start: f64, turn: f64) -> Piece {
        Piece::Arc {
            center,
            radius,
            start,
            turn,
        }
    }

    #[test]
    fn arcs_through_three_points_keep_their_direction() {
        for (m, turn) in [([0., 1.], -PI), ([0., -1.], PI)] {
            let Some(Piece::Arc {
                center,
                radius,
                turn: got,
                ..
            }) = Piece::arc([-1., 0.], m, [1., 0.])
            else {
                panic!("no arc");
            };
            assert!(apart(center, [0., 0.]) < 1e-12 && (radius - 1.).abs() < 1e-12);
            assert!((got - turn).abs() < 1e-12);
        }
        assert!(Piece::arc([0., 0.], [1., 0.], [2., 0.]).is_none());
    }

    #[test]
    fn overlaps_are_told_from_neighbours() {
        // A loop to the right that ends across, before, or beside the first run.
        let looped = |last: Piece| vec![UP, arc([10., 30.], 10., PI, -1.5 * PI), last];
        let to = |x: f64| Piece::Line {
            from: [10., 20.],
            to: [x, 20.],
        };
        assert!(sweep(looped(to(-20.)), 1.).check().is_err());
        assert!(sweep(looped(to(0.5)), 1.).check().is_err());
        assert!(sweep(looped(to(2.)), 1.).check().is_ok());
        // A hairpin whose legs are 6 apart holds a section 5 wide, not 7.
        let hairpin = |half| {
            let back = Piece::Line {
                from: [6., 30.],
                to: [6., 0.],
            };
            sweep(vec![UP, arc([3., 30.], 3., PI, -PI), back], half)
        };
        assert!(hairpin(2.5).check().is_ok());
        assert!(hairpin(3.5).check().is_err());
        // Two arcs of one circle: most of a turn is fine, more than one is not.
        let round = |more| {
            let first = arc([0., 0.], 10., 0., 1.5 * PI);
            sweep(vec![first, arc([0., 0.], 10., 1.5 * PI, more)], 1.)
        };
        assert!(round(0.4 * PI).check().is_ok());
        assert!(round(0.5 * PI).check().is_err());
        assert!(round(PI).check().is_err());
    }

    #[test]
    fn sections_may_stand_anywhere_on_the_path_but_not_beside_it() {
        let bent = || {
            vec![
                UP,
                arc([10., 30.], 10., PI, -PI / 2.),
                Piece::Line {
                    from: [10., 40.],
                    to: [40., 40.],
                },
            ]
        };
        let volume = 4. * (60. + PI / 2. * 10.);
        for y in [0., 5., 30.] {
            let shape = placed(bent(), false, 0., 1., across(y));
            assert_eq!(shape.starts_square(), y == 0.);
            assert!((shape.volume_and_moment().unwrap().0 - volume).abs() < 1e-9);
        }
        for y in [-0.1, -10., 50.] {
            let error = placed(bent(), false, 0., 1., across(y))
                .check()
                .unwrap_err();
            assert!(error.to_string().contains("does not reach"), "{error}");
        }
        // A slanted section is sound, but its volume is not predicted.
        let slanted = SketchPlacement {
            x_axis_m: [0.8, 0.6, 0.],
            ..across(5.)
        };
        let shape = placed(bent(), false, 0., 1., slanted);
        shape.check().unwrap();
        assert!(shape.volume_and_moment().is_err());
    }

    #[test]
    fn closed_paths_need_smooth_corners_and_room() {
        let ring = || {
            let half = |start| arc([0., 0.], 10., start, PI);
            vec![half(0.), half(PI)]
        };
        for middle in [10., -10., 11.] {
            let shape = placed(ring(), true, middle, 1., across(0.));
            let wanted = 4. * TAU * f64::abs(middle);
            let volume = shape.volume_and_moment().unwrap().0;
            assert!((volume - wanted).abs() < 1e-9, "{volume}");
        }
        assert!(placed(ring(), true, 10., 10.5, across(0.)).check().is_err());
        let corners = [[0., 0.], [0., 20.], [20., 20.], [20., 0.]];
        let square = (0..4)
            .map(|i| Piece::Line {
                from: corners[i],
                to: corners[(i + 1) % 4],
            })
            .collect();
        let error = placed(square, true, 0., 1., across(5.))
            .check()
            .unwrap_err();
        assert!(error.to_string().contains("sharp corner"), "{error}");
        // A slot whose straight sides are 6 apart holds a section 5 wide, not 7.
        let slot = |half| {
            let line = |from, to| Piece::Line { from, to };
            let path = vec![
                line([0., 0.], [0., 30.]),
                arc([3., 30.], 3., PI, -PI),
                line([6., 30.], [6., 0.]),
                arc([3., 0.], 3., 0., -PI),
            ];
            placed(path, true, 0., half, across(10.))
        };
        slot(2.5).check().unwrap();
        assert!(slot(3.5).check().is_err());
    }
}
