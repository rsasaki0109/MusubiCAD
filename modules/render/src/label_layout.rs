//! MCAD-P17-053: moves labels apart on the screen.

use crate::overlay::OverlayLabel;
use crate::stroke_font::{text_width, GLYPH_HEIGHT};

/// Free space around each text, in units of the stroke font.
const GAP: f32 = 1.5;
/// Search steps to each side, in half text heights across and whole rows up.
const COLUMNS: i32 = 40;
const ROWS: i32 = 20;

/// Directions of the screen, and the eye for a perspective view.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Screen {
    pub right: [f32; 3],
    pub up: [f32; 3],
    pub eye: Option<[f32; 3]>,
}

/// Where a label is drawn, and the line that ties it to its place if it moved away.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Placed {
    pub position: [f32; 3],
    pub leader: Option<[[f32; 3]; 2]>,
}

/// A text on the screen: lower left corner and size.
#[derive(Clone, Copy)]
struct Area {
    at: [f32; 2],
    size: [f32; 2],
}

impl Area {
    fn overlaps(&self, other: &Self) -> bool {
        (0..2).all(|i| {
            self.at[i] < other.at[i] + other.size[i] && other.at[i] < self.at[i] + self.size[i]
        })
    }
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn moved(from: [f32; 3], screen: &Screen, across: f32, up: f32) -> [f32; 3] {
    std::array::from_fn(|i| from[i] + screen.right[i] * across + screen.up[i] * up)
}

impl Screen {
    /// Position on the screen and distance in front of the eye.
    fn project(&self, point: [f32; 3]) -> Option<([f32; 2], f32)> {
        let Some(eye) = self.eye else {
            return Some(([dot(point, self.right), dot(point, self.up)], 1.));
        };
        let (r, u) = (self.right, self.up);
        let back = [
            r[1] * u[2] - r[2] * u[1],
            r[2] * u[0] - r[0] * u[2],
            r[0] * u[1] - r[1] * u[0],
        ];
        let seen = std::array::from_fn(|i| point[i] - eye[i]);
        let depth = -dot(seen, back);
        (depth > f32::EPSILON).then(|| ([dot(seen, r) / depth, dot(seen, u) / depth], depth))
    }
}

/// Places every label at the nearest free spot, in the order of `labels`.
///
/// Dimensions choose before one- and two-letter constraint symbols. A label
/// keeps its place if that is free. One that finds no room keeps it as well.
pub(crate) fn place(labels: &[OverlayLabel], scale: f32, screen: &Screen) -> Vec<Placed> {
    let mut steps: Vec<(i32, i32)> = (-ROWS..=ROWS)
        .flat_map(|row| (-COLUMNS..=COLUMNS).map(move |column| (column, row)))
        .collect();
    // Half a height across and a whole row up: compare in half heights.
    steps.sort_by_key(|(column, row)| (column * column + 4 * row * row, *row < 0, *column < 0));

    let mut placed: Vec<Placed> = labels
        .iter()
        .map(|label| Placed {
            position: label.position,
            leader: None,
        })
        .collect();
    let is_symbol = |i: &usize| labels[*i].text.chars().count() <= 2;
    let mut order: Vec<usize> = (0..labels.len()).collect();
    order.sort_by_key(is_symbol);

    let mut taken: Vec<Area> = Vec::new();
    for i in order {
        let label = &labels[i];
        let Some((at, depth)) = screen.project(label.position) else {
            continue;
        };
        let unit = scale / depth;
        let row = GLYPH_HEIGHT + GAP;
        let size = [(text_width(&label.text) + GAP) * unit, row * unit];
        let area = |(column, rows): (i32, i32)| Area {
            at: [
                at[0] + column as f32 * 0.5 * row * unit,
                at[1] + rows as f32 * row * unit,
            ],
            size,
        };
        let step = steps
            .iter()
            .copied()
            .find(|step| !taken.iter().any(|other| other.overlaps(&area(*step))))
            .unwrap_or((0, 0));
        taken.push(area(step));
        let (across, up) = (
            step.0 as f32 * 0.5 * row * scale,
            step.1 as f32 * row * scale,
        );
        placed[i].position = moved(label.position, screen, across, up);
        if across.hypot(up) > 1.5 * row * scale {
            // From the old place to the nearest point of the text.
            let nearest = |from: f32, length: f32| (-from).clamp(0., length * scale);
            let end = moved(
                placed[i].position,
                screen,
                nearest(across, text_width(&label.text)),
                nearest(up, GLYPH_HEIGHT),
            );
            placed[i].leader = Some([label.position, end]);
        }
    }
    placed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::camera::OrbitCamera;

    fn label(text: &str, position: [f32; 3]) -> OverlayLabel {
        OverlayLabel {
            position,
            text: text.into(),
            right: [1., 0., 0.],
            up: [0., 1., 0.],
        }
    }

    fn view(yaw_rad: f32) -> Screen {
        let camera = OrbitCamera {
            target: [0.; 3],
            distance: 0.3,
            yaw_rad,
            pitch_rad: 0.5,
            fov_y_deg: 45.,
            aspect: 1.,
        };
        let (right, up) = camera.billboard_basis();
        Screen {
            right,
            up,
            eye: Some(camera.eye_position()),
        }
    }

    /// Corners of the drawn text on the screen.
    fn text_area(label: &OverlayLabel, at: &Placed, scale: f32, screen: &Screen) -> Area {
        let (from, depth) = screen.project(at.position).unwrap();
        let size = [text_width(&label.text), GLYPH_HEIGHT].map(|v| v * scale / depth);
        Area { at: from, size }
    }

    #[test]
    fn crowded_labels_do_not_overlap_from_any_side() {
        // Forty labels at different depths behind nearly the same spot.
        let texts = ["R18.0 mm", "H", "96.0 mm", "//"];
        let labels: Vec<_> = (0..40)
            .map(|i| {
                label(
                    texts[i % 4],
                    [0.0005 * (i % 7) as f32, 0., 0.002 * i as f32],
                )
            })
            .collect();
        let scale = 0.0005;
        for yaw in [0., 0.7, 2., 4.] {
            let screen = view(yaw);
            let placed = place(&labels, scale, &screen);
            let areas: Vec<_> = labels
                .iter()
                .zip(&placed)
                .map(|(label, at)| text_area(label, at, scale, &screen))
                .collect();
            for (i, a) in areas.iter().enumerate() {
                for b in &areas[i + 1..] {
                    assert!(!a.overlaps(b), "yaw {yaw}");
                }
            }
            assert!(placed.iter().any(|p| p.leader.is_some()));
            assert_eq!(placed, place(&labels, scale, &screen));
        }
    }

    #[test]
    fn labels_with_room_stay_and_dimensions_come_first() {
        let screen = view(0.7);
        let apart = [label("H", [0.; 3]), label("80.0 mm", [0., 0.05, 0.])];
        for (label, at) in apart.iter().zip(place(&apart, 0.0005, &screen)) {
            assert_eq!((at.position, at.leader), (label.position, None));
        }
        // The symbol gives way to the dimension, by one row and without a line.
        let same = [label("H", [0.; 3]), label("80.0 mm", [0.; 3])];
        let placed = place(&same, 0.0005, &screen);
        assert_eq!(placed[1].position, [0.; 3]);
        assert_ne!(placed[0].position, [0.; 3]);
        assert_eq!(placed[0].leader, None);
    }

    #[test]
    fn labels_behind_the_eye_are_left_alone() {
        let screen = view(0.);
        let eye = screen.eye.unwrap();
        let behind = [
            label("H", eye.map(|v| v * 2.)),
            label("V", eye.map(|v| v * 2.)),
        ];
        for (label, at) in behind.iter().zip(place(&behind, 0.0005, &screen)) {
            assert_eq!(at.position, label.position);
        }
    }
}
