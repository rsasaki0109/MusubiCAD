//! Minimal vector stroke font for overlay labels.

type Segment = ([f32; 2], [f32; 2]);

const CELL_WIDTH: f32 = 6.0;
/// Height of digits and capitals in the units of the strokes; y points up.
pub const GLYPH_HEIGHT: f32 = 8.0;

fn strokes_for_char(ch: char) -> &'static [Segment] {
    match ch {
        '0' => &[
            ([1.0, 0.0], [5.0, 0.0]),
            ([5.0, 0.0], [5.0, 8.0]),
            ([5.0, 8.0], [1.0, 8.0]),
            ([1.0, 8.0], [1.0, 0.0]),
        ],
        '1' => &[
            ([2.0, 7.0], [3.0, 8.0]),
            ([3.0, 8.0], [3.0, 0.0]),
            ([1.0, 0.0], [5.0, 0.0]),
        ],
        '2' => &[
            ([1.0, 8.0], [5.0, 8.0]),
            ([5.0, 8.0], [5.0, 4.0]),
            ([5.0, 4.0], [1.0, 4.0]),
            ([1.0, 4.0], [1.0, 0.0]),
            ([1.0, 0.0], [5.0, 0.0]),
        ],
        '3' => &[
            ([1.0, 8.0], [5.0, 8.0]),
            ([5.0, 8.0], [5.0, 0.0]),
            ([5.0, 0.0], [1.0, 0.0]),
            ([1.0, 4.0], [5.0, 4.0]),
        ],
        '4' => &[
            ([1.0, 8.0], [1.0, 4.0]),
            ([1.0, 4.0], [5.0, 4.0]),
            ([5.0, 8.0], [5.0, 0.0]),
        ],
        '5' => &[
            ([5.0, 8.0], [1.0, 8.0]),
            ([1.0, 8.0], [1.0, 4.0]),
            ([1.0, 4.0], [5.0, 4.0]),
            ([5.0, 4.0], [5.0, 0.0]),
            ([5.0, 0.0], [1.0, 0.0]),
        ],
        '6' => &[
            ([5.0, 8.0], [1.0, 8.0]),
            ([1.0, 8.0], [1.0, 0.0]),
            ([1.0, 0.0], [5.0, 0.0]),
            ([5.0, 0.0], [5.0, 4.0]),
            ([5.0, 4.0], [1.0, 4.0]),
        ],
        '7' => &[([1.0, 8.0], [5.0, 8.0]), ([5.0, 8.0], [2.0, 0.0])],
        '8' => &[
            ([1.0, 0.0], [5.0, 0.0]),
            ([5.0, 0.0], [5.0, 8.0]),
            ([5.0, 8.0], [1.0, 8.0]),
            ([1.0, 8.0], [1.0, 0.0]),
            ([1.0, 4.0], [5.0, 4.0]),
        ],
        '9' => &[
            ([1.0, 0.0], [5.0, 0.0]),
            ([5.0, 0.0], [5.0, 8.0]),
            ([5.0, 8.0], [1.0, 8.0]),
            ([1.0, 8.0], [1.0, 4.0]),
            ([1.0, 4.0], [5.0, 4.0]),
        ],
        '-' => &[([1.0, 4.0], [5.0, 4.0])],
        'm' => &[
            ([1.0, 0.0], [1.0, 5.0]),
            ([1.0, 5.0], [5.0, 5.0]),
            ([5.0, 5.0], [5.0, 0.0]),
            ([3.0, 5.0], [3.0, 0.0]),
        ],
        '/' => &[([1.0, 0.0], [5.0, 8.0])],
        '=' => &[([1.0, 3.0], [5.0, 3.0]), ([1.0, 5.0], [5.0, 5.0])],
        '<' => &[([5.0, 7.0], [1.0, 4.0]), ([1.0, 4.0], [5.0, 1.0])],
        'D' => &[
            ([1.0, 0.0], [1.0, 8.0]),
            ([1.0, 8.0], [3.0, 8.0]),
            ([3.0, 8.0], [5.0, 6.0]),
            ([5.0, 6.0], [5.0, 2.0]),
            ([5.0, 2.0], [3.0, 0.0]),
            ([3.0, 0.0], [1.0, 0.0]),
        ],
        'H' => &[
            ([1.0, 0.0], [1.0, 8.0]),
            ([1.0, 4.0], [5.0, 4.0]),
            ([5.0, 0.0], [5.0, 8.0]),
        ],
        'M' => &[
            ([1.0, 0.0], [1.0, 8.0]),
            ([1.0, 8.0], [3.0, 4.0]),
            ([3.0, 4.0], [5.0, 8.0]),
            ([5.0, 8.0], [5.0, 0.0]),
        ],
        'P' => &[
            ([1.0, 0.0], [1.0, 8.0]),
            ([1.0, 8.0], [5.0, 8.0]),
            ([5.0, 8.0], [5.0, 4.0]),
            ([5.0, 4.0], [1.0, 4.0]),
        ],
        'R' => &[
            ([1.0, 0.0], [1.0, 8.0]),
            ([1.0, 8.0], [5.0, 8.0]),
            ([5.0, 8.0], [5.0, 4.0]),
            ([5.0, 4.0], [1.0, 4.0]),
            ([3.0, 4.0], [5.0, 0.0]),
        ],
        'S' => &[
            ([5.0, 8.0], [1.0, 8.0]),
            ([1.0, 8.0], [1.0, 4.0]),
            ([1.0, 4.0], [5.0, 4.0]),
            ([5.0, 4.0], [5.0, 0.0]),
            ([5.0, 0.0], [1.0, 0.0]),
        ],
        'T' => &[([1.0, 8.0], [5.0, 8.0]), ([3.0, 8.0], [3.0, 0.0])],
        'V' => &[([1.0, 8.0], [3.0, 0.0]), ([3.0, 0.0], [5.0, 8.0])],
        '.' => &[
            ([2.5, 0.0], [3.5, 0.0]),
            ([3.5, 0.0], [3.5, 1.0]),
            ([3.5, 1.0], [2.5, 1.0]),
            ([2.5, 1.0], [2.5, 0.0]),
        ],
        ' ' => &[],
        _ => &[([1.0, 1.0], [5.0, 7.0]), ([5.0, 1.0], [1.0, 7.0])],
    }
}

/// Width of `text` in units of the font.
pub fn text_width(text: &str) -> f32 {
    text.chars().count() as f32 * (CELL_WIDTH + 1.0)
}

/// Append world-space line segments that spell `text` at `origin`.
pub fn append_text_lines(
    text: &str,
    origin: [f32; 3],
    right: [f32; 3],
    up: [f32; 3],
    scale: f32,
    out: &mut Vec<[f32; 3]>,
) {
    let mut cursor = 0.0_f32;
    for ch in text.chars() {
        let strokes = strokes_for_char(ch);
        for (start, end) in strokes {
            let start_world = glyph_point(origin, right, up, scale, cursor, *start);
            let end_world = glyph_point(origin, right, up, scale, cursor, *end);
            out.push(start_world);
            out.push(end_world);
        }
        cursor += CELL_WIDTH + 1.0;
    }
}

fn glyph_point(
    origin: [f32; 3],
    right: [f32; 3],
    up: [f32; 3],
    scale: f32,
    cursor: f32,
    point: [f32; 2],
) -> [f32; 3] {
    let local_x = (cursor + point[0]) * scale;
    let local_y = point[1] * scale;
    [
        origin[0] + right[0] * local_x + up[0] * local_y,
        origin[1] + right[1] * local_x + up[1] * local_y,
        origin[2] + right[2] * local_x + up[2] * local_y,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_produces_segments() {
        let mut lines = Vec::new();
        append_text_lines(
            "12 mm",
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            0.001,
            &mut lines,
        );
        assert!(lines.len() > 10);
    }

    #[test]
    fn every_label_character_has_its_own_strokes() {
        let unknown = strokes_for_char('?');
        let used = "0123456789.-m/=<DHMPRSTV";
        for (index, ch) in used.char_indices() {
            let strokes = strokes_for_char(ch);
            assert!(!strokes.is_empty() && strokes != unknown, "{ch}");
            // 5 and S look alike.
            let alike = |other: char| matches!((other, ch), ('5', 'S'));
            assert!(used[..index]
                .chars()
                .all(|other| alike(other) || strokes_for_char(other) != strokes));
            for point in strokes.iter().flat_map(|(a, b)| [a, b]) {
                assert!((0.0..=CELL_WIDTH).contains(&point[0]));
                assert!((0.0..=GLYPH_HEIGHT).contains(&point[1]));
            }
        }
    }

    #[test]
    fn digits_stand_upright() {
        let has = |ch, stroke: Segment| strokes_for_char(ch).contains(&stroke);
        assert!(has('7', ([1.0, 8.0], [5.0, 8.0])) && has('2', ([1.0, 0.0], [5.0, 0.0])));
        // The open half of a 4 is at the top, the bowl of a 6 at the bottom, of a 9 at the top.
        assert!(has('4', ([1.0, 8.0], [1.0, 4.0])) && has('6', ([5.0, 0.0], [5.0, 4.0])));
        assert!(has('9', ([1.0, 8.0], [1.0, 4.0])));
    }
}
