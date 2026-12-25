// SPDX-License-Identifier: GPL-3.0-or-later
// Copied from gimbal-text bdf9adb crates/gt-ui/src/terminal/boxes.rs
//! Lines, corners and blocks, drawn to the cell.
//!
//! A program builds its frames from characters: `┌─┐`, `│`, `█`. In a font they
//! are a fraction of a pixel short of the cell, so every frame has a seam at
//! each row. Drawn here, one cell's line ends where the next one's starts. Other
//! terminals do the same.

use gtk::prelude::*;
use gtk::{gdk, graphene, gsk};

const FIRST: char = '\u{2500}';
const LAST: char = '\u{259f}';

pub fn is_ours(character: char) -> bool {
    (FIRST..=LAST).contains(&character)
}

/// The cell to draw in, in whole screen pixels.
#[derive(Clone, Copy, Debug)]
pub struct Cell {
    pub width: f32,
    pub height: f32,
    /// The thickness of a light line.
    pub line: f32,
}

const NONE: u16 = 0;
const HEAVY: u16 = 2;
const DOUBLE: u16 = 3;

/// The four arms of each line character from U+2500, as `0xLRUD`: left, right,
/// up, down. 1 is a light line, 2 a heavy one, 3 a double one. Zero for the
/// dashes, arcs and diagonals.
#[rustfmt::skip]
const ARMS: [u16; 128] = [
    0x1100, 0x2200, 0x0011, 0x0022, 0, 0, 0, 0, 0, 0, 0, 0, 0x0101, 0x0201, 0x0102, 0x0202,
    0x1001, 0x2001, 0x1002, 0x2002, 0x0110, 0x0210, 0x0120, 0x0220,
    0x1010, 0x2010, 0x1020, 0x2020, 0x0111, 0x0211, 0x0121, 0x0112,
    0x0122, 0x0221, 0x0212, 0x0222, 0x1011, 0x2011, 0x1021, 0x1012,
    0x1022, 0x2021, 0x2012, 0x2022, 0x1101, 0x2101, 0x1201, 0x2201,
    0x1102, 0x2102, 0x1202, 0x2202, 0x1110, 0x2110, 0x1210, 0x2210,
    0x1120, 0x2120, 0x1220, 0x2220, 0x1111, 0x2111, 0x1211, 0x2211,
    0x1121, 0x1112, 0x1122, 0x2121, 0x1221, 0x2112, 0x1212, 0x2221,
    0x2212, 0x2122, 0x1222, 0x2222, 0, 0, 0, 0,
    0x3300, 0x0033, 0x0301, 0x0103, 0x0303, 0x3001, 0x1003, 0x3003,
    0x0310, 0x0130, 0x0330, 0x3010, 0x1030, 0x3030, 0x0311, 0x0133,
    0x0333, 0x3011, 0x1033, 0x3033, 0x3301, 0x1103, 0x3303, 0x3310,
    0x1130, 0x3330, 0x3311, 0x1133, 0x3333, 0, 0, 0,
    0, 0, 0, 0, 0x1000, 0x0010, 0x0100, 0x0001,
    0x2000, 0x0020, 0x0200, 0x0002, 0x1200, 0x0012, 0x2100, 0x0021,
];

/// A rectangle as left, top, right, bottom.
type Edges = [f32; 4];

/// The arm to one side of the middle.
struct Arm {
    weight: u16,
    /// The arm on the other side of the middle.
    opposite: u16,
    /// The arms across, the one nearer the start of the cell first.
    across: [u16; 2],
}

/// Where a line of this weight lies across a cell `size` wide: its near edge
/// and its thickness.
fn band(weight: u16, size: f32, line: f32) -> (f32, f32) {
    let thick = match weight {
        HEAVY => 2.0 * line,
        DOUBLE => 3.0 * line,
        _ => line,
    };
    (((size - thick) / 2.0).floor(), thick)
}

impl Arm {
    /// Its strokes, as `(start, end, near edge, far edge)`. An arm to the right
    /// or down runs from `start` to the end of the cell, and one to the left or
    /// up from the beginning to `end`. That is where it meets the arms across.
    fn strokes(&self, long: f32, size_across: f32, line: f32) -> Vec<(f32, f32, f32, f32)> {
        let (near, thick) = band(self.weight, size_across, line);
        let up_to = |weight| {
            let (from, thick) = band(weight, long, line);
            (from, from + thick)
        };
        let (double, double_end) = up_to(DOUBLE);
        // The nearer line of a double one, so that its middle stays open.
        let inside = (double + 2.0 * line, double + line);
        if self.weight == DOUBLE {
            let meets = |own: u16, other: u16| {
                if own == DOUBLE {
                    inside
                } else if other == DOUBLE {
                    (double, double_end)
                } else {
                    up_to(1)
                }
            };
            let [first, last] = self.across;
            let far = near + 2.0 * line;
            let (from, to) = meets(first, last);
            let (far_from, far_to) = meets(last, first);
            return vec![
                (from, to, near, near + line),
                (far_from, far_to, far, far + line),
            ];
        }
        let doubles = self.across.iter().filter(|arm| **arm == DOUBLE).count();
        let (start, end) = match doubles {
            2 if self.opposite == NONE => inside,
            1 if self.opposite == NONE => (double, double_end),
            // Over the whole of the thickest one, to fill the corner.
            0 if self.across != [NONE; 2] => up_to(self.across[0].max(self.across[1])),
            _ => up_to(1),
        };
        vec![(start, end, near, near + thick)]
    }
}

/// The rectangles of a line character, but for arcs and diagonals.
fn lines(character: char, cell: Cell) -> Vec<Edges> {
    let index = character as usize - FIRST as usize;
    let Cell {
        width,
        height,
        line,
    } = cell;
    // The dashes: how many, heavy or not, down or across.
    let dashes = match index {
        0x04..=0x07 => 3,
        0x08..=0x0b => 4,
        0x4c..=0x4f => 2,
        _ => 0,
    };
    if dashes > 0 {
        let weight = 1 + (index as u16 & 1);
        let down = index & 2 != 0;
        let (long, across) = if down {
            (height, width)
        } else {
            (width, height)
        };
        let (near, thick) = band(weight, across, line);
        return (0..dashes)
            .map(|number| {
                let at = |part: usize| (long * part as f32 / dashes as f32).round();
                let gap = ((long / dashes as f32) / 3.0).round().max(1.0);
                let (from, to) = (at(number), at(number + 1) - gap);
                if down {
                    [near, from, near + thick, to]
                } else {
                    [from, near, to, near + thick]
                }
            })
            .collect();
    }
    let arms = ARMS[index];
    let [left, right, up, down] = [12, 8, 4, 0].map(|shift| arms >> shift & 0xf);
    let mut out = Vec::new();
    for (weight, opposite, across, is_down, is_far) in [
        (left, right, [up, down], false, false),
        (right, left, [up, down], false, true),
        (up, down, [left, right], true, false),
        (down, up, [left, right], true, true),
    ] {
        if weight == NONE {
            continue;
        }
        let arm = Arm {
            weight,
            opposite,
            across,
        };
        let (long, size_across) = if is_down {
            (height, width)
        } else {
            (width, height)
        };
        for (start, end, near, far) in arm.strokes(long, size_across, line) {
            let (from, to) = if is_far { (start, long) } else { (0.0, end) };
            out.push(if is_down {
                [near, from, far, to]
            } else {
                [from, near, to, far]
            });
        }
    }
    out
}

/// The rectangles of a block character, and how solid they are.
fn blocks(character: char, cell: Cell) -> (Vec<Edges>, f32) {
    let Cell { width, height, .. } = cell;
    let index = character as usize - 0x2580;
    let part = |size: f32, eighths: usize| (size * eighths as f32 / 8.0).round();
    let solid = match index {
        0x11 => 0.25,
        0x12 => 0.5,
        0x13 => 0.75,
        _ => 1.0,
    };
    let edges = match index {
        0x00 => vec![[0.0, 0.0, width, part(height, 4)]],
        0x01..=0x07 => vec![[0.0, part(height, 8 - index), width, height]],
        0x09..=0x0f => vec![[0.0, 0.0, part(width, 16 - index), height]],
        0x10 => vec![[part(width, 4), 0.0, width, height]],
        0x14 => vec![[0.0, 0.0, width, part(height, 1)]],
        0x15 => vec![[width - part(width, 1), 0.0, width, height]],
        0x16.. => {
            // The quarters: 1 upper left, 2 upper right, 4 lower left, 8 lower
            // right.
            let quarters = [4, 8, 1, 13, 9, 7, 11, 2, 6, 14][index - 0x16];
            let (x, y) = (part(width, 4), part(height, 4));
            [
                [0.0, 0.0, x, y],
                [x, 0.0, width, y],
                [0.0, y, x, height],
                [x, y, width, height],
            ]
            .into_iter()
            .enumerate()
            .filter(|(bit, _)| quarters >> bit & 1 == 1)
            .map(|(_, edges)| edges)
            .collect()
        }
        // The full block and the shades.
        _ => vec![[0.0, 0.0, width, height]],
    };
    (edges, solid)
}

/// Draw `count` of the same character side by side, the first with its left
/// edge at `x`.
pub fn draw(
    snapshot: &gtk::Snapshot,
    character: char,
    count: u16,
    x: f32,
    cell: Cell,
    ink: &gdk::RGBA,
) {
    // Strokes overlap where they meet, which shows if they let light through.
    let faint = ink.alpha() < 1.0;
    let solid_ink = ink.with_alpha(1.0);
    if faint {
        snapshot.push_opacity(f64::from(ink.alpha()));
    }
    let append = |edges: Edges, x: f32, ink: &gdk::RGBA| {
        let [left, top, right, bottom] = edges;
        let bounds = graphene::Rect::new(x + left, top, right - left, bottom - top);
        snapshot.append_color(ink, &bounds);
    };
    let step = |number: u16| x + f32::from(number) * cell.width;
    match character {
        '\u{256d}'..='\u{2573}' => {
            for number in 0..count {
                draw_curve(snapshot, character, step(number), cell, &solid_ink);
            }
        }
        '\u{2580}'.. => {
            let (edges, solid) = blocks(character, cell);
            let ink = solid_ink.with_alpha(solid);
            for number in 0..count {
                for edges in &edges {
                    append(*edges, step(number), &ink);
                }
            }
        }
        _ => {
            let strokes = lines(character, cell);
            if matches!(character, '─' | '━' | '═') {
                // A row of them is one line. Its left arms have every stroke.
                for [left, top, _, bottom] in strokes {
                    if left == 0.0 {
                        let right = cell.width * f32::from(count);
                        append([0.0, top, right, bottom], x, &solid_ink);
                    }
                }
            } else {
                for number in 0..count {
                    for edges in &strokes {
                        append(*edges, step(number), &solid_ink);
                    }
                }
            }
        }
    }
    if faint {
        snapshot.pop();
    }
}

/// The rounded corners and the diagonals.
fn draw_curve(snapshot: &gtk::Snapshot, character: char, x: f32, cell: Cell, ink: &gdk::RGBA) {
    let Cell {
        width,
        height,
        line,
    } = cell;
    let path = gsk::PathBuilder::new();
    let middle_x = x + band(1, width, line).0 + line / 2.0;
    let middle_y = band(1, height, line).0 + line / 2.0;
    let radius = (width / 2.0).min(height / 2.0).floor();
    let corner = |to_right: bool, to_bottom: bool| {
        let (side, end_x) = if to_right {
            (1.0, x + width)
        } else {
            (-1.0, x)
        };
        let (down, end_y) = if to_bottom {
            (1.0, height)
        } else {
            (-1.0, 0.0)
        };
        path.move_to(end_x, middle_y);
        path.line_to(middle_x + side * radius, middle_y);
        path.arc_to(middle_x, middle_y, middle_x, middle_y + down * radius);
        path.line_to(middle_x, end_y);
    };
    let is_diagonal = character >= '\u{2571}';
    match character {
        '╭' => corner(true, true),
        '╮' => corner(false, true),
        '╯' => corner(false, false),
        '╰' => corner(true, false),
        _ => {
            // Past the corners, and then cut off there, so it has no blunt end.
            let (more_x, more_y) = (width / 2.0, height / 2.0);
            if character != '╲' {
                path.move_to(x + width + more_x, -more_y);
                path.line_to(x - more_x, height + more_y);
            }
            if character != '╱' {
                path.move_to(x - more_x, -more_y);
                path.line_to(x + width + more_x, height + more_y);
            }
        }
    }
    if is_diagonal {
        snapshot.push_clip(&graphene::Rect::new(x, 0.0, width, height));
    }
    snapshot.append_stroke(&path.to_path(), &gsk::Stroke::new(line), ink);
    if is_diagonal {
        snapshot.pop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CELL: Cell = Cell {
        width: 10.0,
        height: 21.0,
        line: 1.0,
    };

    /// Which pixels of the cell a character fills, as rows of text.
    fn picture(character: char) -> Vec<String> {
        let edges = if character < '\u{2580}' {
            lines(character, CELL)
        } else {
            blocks(character, CELL).0
        };
        (0..CELL.height as usize)
            .map(|y| {
                (0..CELL.width as usize)
                    .map(|x| {
                        let (x, y) = (x as f32, y as f32);
                        let filled = edges.iter().any(|[left, top, right, bottom]| {
                            *left <= x && x < *right && *top <= y && y < *bottom
                        });
                        if filled { '#' } else { '.' }
                    })
                    .collect()
            })
            .collect()
    }

    fn all() -> impl Iterator<Item = char> {
        FIRST..=LAST
    }

    #[test]
    fn every_character_is_whole_pixels_inside_its_cell() {
        for character in all().filter(|c| !('\u{256d}'..='\u{2573}').contains(c)) {
            let edges = if character < '\u{2580}' {
                lines(character, CELL)
            } else {
                blocks(character, CELL).0
            };
            assert!(!edges.is_empty(), "{character}");
            for [left, top, right, bottom] in edges {
                assert!(
                    left >= 0.0 && left < right && right <= CELL.width,
                    "{character}"
                );
                assert!(
                    top >= 0.0 && top < bottom && bottom <= CELL.height,
                    "{character}"
                );
                for edge in [left, top, right, bottom] {
                    assert_eq!(edge.fract(), 0.0, "{character}");
                }
            }
        }
    }

    #[test]
    fn lines_that_point_at_each_other_meet() {
        let side = |character: char, at: usize| -> String {
            picture(character)
                .iter()
                .map(|row| row.as_bytes()[at] as char)
                .collect()
        };
        for (index, arms) in ARMS.iter().enumerate().filter(|(_, arms)| **arms != 0) {
            let character = char::from_u32(FIRST as u32 + index as u32).unwrap();
            let rows = picture(character);
            // An arm fills just what a plain line of its weight does at the
            // edge of the cell, and nothing else reaches the edge.
            let plain = |weight: u16, down: bool| match (weight, down) {
                (0, _) => ' ',
                (1, false) => '─',
                (2, false) => '━',
                (3, false) => '═',
                (1, true) => '│',
                (2, true) => '┃',
                _ => '║',
            };
            for (shift, at) in [(12, 0), (8, 9)] {
                let line = plain(arms >> shift & 0xf, false);
                let expected = if line == ' ' {
                    ".".repeat(21)
                } else {
                    side(line, at)
                };
                assert_eq!(side(character, at), expected, "{character} at {at}");
            }
            for (shift, at) in [(4, 0), (0, 20)] {
                let line = plain(arms >> shift & 0xf, true);
                let expected = if line == ' ' {
                    ".".repeat(10)
                } else {
                    picture(line)[at].clone()
                };
                assert_eq!(rows[at], expected, "{character} at {at}");
            }
        }
    }

    #[test]
    fn corners_are_filled_and_double_ones_stay_open() {
        assert_eq!(
            &picture('┌')[9..13],
            ["..........", "....######", "....#.....", "....#....."]
        );
        assert_eq!(
            &picture('╬')[8..14],
            [
                "...#.#....",
                "####.#####",
                "..........",
                "####.#####",
                "...#.#....",
                "...#.#...."
            ]
        );
        assert_eq!(
            &picture('╔')[8..14],
            [
                "..........",
                "...#######",
                "...#......",
                "...#.#####",
                "...#.#....",
                "...#.#...."
            ]
        );
        assert_eq!(
            &picture('╤')[9..13],
            ["##########", "..........", "##########", "....#....."]
        );
        assert_eq!(
            &picture('╓')[9..12],
            ["..........", "...#######", "...#.#...."]
        );
        assert_eq!(
            &picture('╫')[9..12],
            ["...#.#....", "##########", "...#.#...."]
        );
    }

    #[test]
    fn halves_and_quarters_fill_the_cell_between_them() {
        for (one, other) in [
            ('▀', '▄'),
            ('▌', '▐'),
            ('▚', '▞'),
            ('▘', '▟'),
            ('▝', '▙'),
            ('▖', '▜'),
            ('▗', '▛'),
        ] {
            for (a, b) in picture(one).iter().zip(picture(other)) {
                for (a, b) in a.chars().zip(b.chars()) {
                    assert!((a == '#') != (b == '#'), "{one}{other}");
                }
            }
        }
        assert!(picture('█').iter().all(|row| row == "##########"));
        assert_eq!(blocks('▒', CELL).1, 0.5);
    }
}
