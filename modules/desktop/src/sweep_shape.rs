//! ADR-125: exact prediction of a section swept along lines and tangent arcs.
//!
//! The path plane has the coordinates (x, y). A section point keeps its distance
//! `a` to the left of the path and its distance `b` from the path plane. Nothing
//! here reads the swept body.
use crate::loft_shape::gauss;
use crate::predicted_solid::Predicted;
use opencad_core::{OpenCadError, Result};
use opencad_geometry::{ProfileSegment, SketchPlacement, SolvedSketch};
use std::f64::consts::TAU;

type Point = [f64; 2];

/// Largest angle (rad) between a section and the plane across the path.
const SQUARE_TOLERANCE: f64 = 1e-6;
/// Largest angle (rad) between touching path pieces that still counts as smooth.
const SMOOTH_TOLERANCE: f64 = 1e-5;
const DISTANCE_TOLERANCE_M: f64 = 1e-8;
/// The tightest side of a bend keeps at least this share of the bend radius.
const MIN_BEND_SHARE: f64 = 1e-3;
/// Allowed difference in volume, relative to the predicted volume.
const SHAPE_TOLERANCE: f64 = 1e-6;
/// Gauss intervals for each boundary arc of a section.
const ARC_PARTS: usize = 16;

fn invalid(message: &str) -> OpenCadError {
    OpenCadError::validation(format!("sweep creation: {message}"))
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
    fn laps(&self, next: &Self) -> bool {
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
                    && (turn + more).abs() * r >= TAU * r - DISTANCE_TOLERANCE_M
            }
            _ => false,
        }
    }
}

/// Integrals over the section of 1, a, b, a*a and a*b, and the range of `a`.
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
        let nodes = gauss();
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

/// A section that stands square on the start of an open path.
pub(crate) struct Sweep {
    plane: SketchPlacement,
    path: Vec<Piece>,
    section: SectionIntegrals,
}

impl Sweep {
    /// `None` unless the path is open and its start lies in the section's plane,
    /// at a right angle to it. Both sketches must carry their placement.
    pub fn new(section: &SolvedSketch, path: &SolvedSketch) -> Option<Self> {
        let (plane, across) = (path.placement?, section.placement?);
        if path.closed
            || path.segments.is_empty()
            || section.ellipse.is_some()
            || section.cubic_bezier.is_some()
        {
            return None;
        }
        let pieces = path
            .segments
            .iter()
            .map(|s| Piece::new(s, |p| p))
            .collect::<Option<Vec<_>>>()?;
        let normal = plane.extrude_direction_m();
        let world = |d: Point| -> [f64; 3] {
            std::array::from_fn(|i| plane.x_axis_m[i] * d[0] + plane.y_axis_m[i] * d[1])
        };
        let (start, along) = pieces.first()?.at(0.);
        let (origin, forward, left) = (
            plane.map_point(start[0], start[1]),
            world(along),
            world([-along[1], along[0]]),
        );
        // The section's axes must have no part along the path, nor its origin.
        let from_start: [f64; 3] = std::array::from_fn(|i| across.origin_m[i] - origin[i]);
        if dot(across.x_axis_m, forward).abs() > SQUARE_TOLERANCE
            || dot(across.y_axis_m, forward).abs() > SQUARE_TOLERANCE
            || dot(from_start, forward).abs() > DISTANCE_TOLERANCE_M
        {
            return None;
        }
        let local = |p: Point| {
            let q = across.map_point(p[0], p[1]);
            let d = std::array::from_fn(|i| q[i] - origin[i]);
            [dot(d, left), dot(d, normal)]
        };
        let outline = if let Some(circle) = &section.circle {
            let ([x, y], r) = (circle.center_m, circle.radius_m);
            let [east, north, west, south] =
                [[x + r, y], [x, y + r], [x - r, y], [x, y - r]].map(local);
            vec![
                Piece::arc(east, north, west)?,
                Piece::arc(west, south, east)?,
            ]
        } else if section.segments.is_empty() {
            let points = &section.points;
            (0..points.len())
                .map(|i| Piece::Line {
                    from: local(points[i]),
                    to: local(points[(i + 1) % points.len()]),
                })
                .collect()
        } else {
            section
                .segments
                .iter()
                .map(|s| Piece::new(s, local))
                .collect::<Option<Vec<_>>>()?
        };
        Some(Self {
            plane,
            path: pieces,
            section: SectionIntegrals::new(&outline),
        })
    }

    pub fn length(&self) -> f64 {
        self.path.iter().map(Piece::length).sum()
    }

    pub fn ends(&self) -> [[f64; 3]; 2] {
        let (first, last) = (&self.path[0], &self.path[self.path.len() - 1]);
        [first.at(0.).0, last.at(1.).0].map(|p| self.plane.map_point(p[0], p[1]))
    }

    /// Refuse shapes that the kernel would build wrongly without an error.
    fn check(&self) -> Result<()> {
        for pair in self.path.windows(2) {
            let (u, v) = (pair[0].at(1.).1, pair[1].at(0.).1);
            let turn = (u[0] * v[1] - u[1] * v[0]).atan2(u[0] * v[0] + u[1] * v[1]);
            if turn.abs() > SMOOTH_TOLERANCE {
                return Err(invalid(
                    "the path has a sharp corner; round it with an arc that continues both sides smoothly",
                ));
            }
        }
        let [low, high] = self.section.range;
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
        // Both sides and both end caps must form one outline that never meets
        // itself. Pieces 0..n are the left side and n+1..=2n the right one.
        let n = self.path.len();
        let side = |a: f64| self.path.iter().map(move |p| p.offset(a));
        let mut outline: Vec<Piece> = side(high).collect();
        let cap = |piece: &Piece, t: f64| Piece::Line {
            from: piece.offset(high).at(t).0,
            to: piece.offset(low).at(t).0,
        };
        outline.push(cap(&self.path[n - 1], 1.));
        outline.extend(side(low).rev());
        outline.push(cap(&self.path[0], 0.));
        let count = outline.len();
        for i in 0..count {
            for j in i + 1..count {
                let next = j == i + 1 || (i == 0 && j == count - 1);
                let meets = if next {
                    outline[i].laps(&outline[j])
                } else {
                    outline[i].touches(&outline[j])
                };
                if meets {
                    return Err(invalid(
                        "the sweep would run into itself; keep the path further apart or use a smaller section",
                    ));
                }
            }
        }
        Ok(())
    }

    /// Exact volume and first moment (Pappus' theorem on every piece).
    pub fn predict(&self) -> Result<Predicted> {
        self.check()?;
        let s = &self.section;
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
        Ok(Predicted {
            volume,
            moment: std::array::from_fn(|i| {
                self.plane.origin_m[i] * volume
                    + self.plane.x_axis_m[i] * sum[0]
                    + self.plane.y_axis_m[i] * sum[1]
                    + normal[i] * sum[2]
            }),
            slack: volume * SHAPE_TOLERANCE,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::PI;

    const UP: Piece = Piece::Line {
        from: [0., 0.],
        to: [0., 30.],
    };

    fn sweep(path: Vec<Piece>, half: f64) -> Sweep {
        let corners = [[-half, -1.], [half, -1.], [half, 1.], [-half, 1.]];
        let outline: Vec<Piece> = (0..4)
            .map(|i| Piece::Line {
                from: corners[i],
                to: corners[(i + 1) % 4],
            })
            .collect();
        Sweep {
            plane: SketchPlacement::global_xy(),
            path,
            section: SectionIntegrals::new(&outline),
        }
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
        assert!(sweep(looped(to(-20.)), 1.).predict().is_err());
        assert!(sweep(looped(to(0.5)), 1.).predict().is_err());
        assert!(sweep(looped(to(2.)), 1.).predict().is_ok());
        // A hairpin whose legs are 6 apart holds a section 5 wide, not 7.
        let hairpin = |half| {
            let back = Piece::Line {
                from: [6., 30.],
                to: [6., 0.],
            };
            sweep(vec![UP, arc([3., 30.], 3., PI, -PI), back], half)
        };
        assert!(hairpin(2.5).predict().is_ok());
        assert!(hairpin(3.5).predict().is_err());
        // Two arcs of one circle: most of a turn is fine, more than one is not.
        let round = |more| {
            let first = arc([0., 0.], 10., 0., 1.5 * PI);
            sweep(vec![first, arc([0., 0.], 10., 1.5 * PI, more)], 1.)
        };
        assert!(round(0.4 * PI).predict().is_ok());
        assert!(round(0.5 * PI).predict().is_err());
        assert!(round(PI).predict().is_err());
    }
}
