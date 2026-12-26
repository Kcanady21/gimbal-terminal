// SPDX-License-Identifier: GPL-3.0-or-later
// Copied from gimbal-text bdf9adb crates/gt-ui/src/terminal/text.rs
//! The terminal's type: the size of a cell, and text that keeps to the grid.
//!
//! Pango chooses the fonts and shapes the text, so ligatures, joined emoji and
//! fallback fonts work. Its glyphs are then given exactly the cells the program
//! counted on, whatever width the font has for them.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{gdk, graphene, gsk, pango};

use gterm_engine::vt::{Run, Style};

use super::boxes;

const SCALE: f32 = pango::SCALE as f32;

/// A piece of shaped text in one font.
struct Piece {
    font: pango::Font,
    glyphs: pango::GlyphString,
    /// From the start of the run, in cells.
    cell: u16,
}

/// The plain characters of one font, so most text needs no shaping.
struct Plain {
    font: pango::Font,
    /// The glyph for each character from space to `~`, fitted to its cell. The
    /// whole record is kept: one part says whether the glyph is a picture with
    /// colours of its own, and only Pango can set that.
    glyphs: [Option<pango::GlyphInfo>; 95],
}

pub struct Type {
    context: pango::Context,
    /// The context belongs to the widget, and GTK changes it in place. This
    /// is what it had.
    description: Option<pango::FontDescription>,
    /// Screen pixels to one of GTK's: 1.5 on a screen at 150%.
    pub scale: f32,
    /// The cell, in whole screen pixels. Its edges would show otherwise.
    pub cell_width: f32,
    pub cell_height: f32,
    baseline: f32,
    line: f32,
    underline_top: f32,
    strike_top: f32,
    /// Regular, bold, italic, both.
    attributes: [pango::AttrList; 4],
    plain: [RefCell<Option<Option<Rc<Plain>>>>; 4],
}

impl Type {
    /// The type of `widget`, which gets its font from the shared stylesheet.
    pub fn of(widget: &impl IsA<gtk::Widget>) -> Self {
        let context = widget.pango_context();
        let had = context.font_description();
        let description = had.clone().unwrap_or_default();
        let metrics = context.metrics(Some(&description), context.language().as_ref());
        let scale = screen_scale(widget) as f32;
        let whole = |units: i32| (units as f32 / SCALE * scale).round() / scale;
        let up = |units: i32| (units as f32 / SCALE * scale).ceil() / scale;
        let pixel = 1.0 / scale;
        let cell_width = whole(metrics.approximate_digit_width()).max(pixel);
        let ascent = up(metrics.ascent());
        let cell_height = (ascent + up(metrics.descent())).max(pixel);
        let line = whole(metrics.underline_thickness()).max(pixel);
        // Pango counts these up from the baseline.
        let underline_top = (ascent - whole(metrics.underline_position())).min(cell_height - line);
        let strike_top = ascent - whole(metrics.strikethrough_position());
        let attributes =
            [(false, false), (true, false), (false, true), (true, true)].map(|(bold, italic)| {
                let mut description = description.clone();
                if bold {
                    description.set_weight(pango::Weight::Bold);
                }
                if italic {
                    description.set_style(pango::Style::Italic);
                }
                let attributes = pango::AttrList::new();
                attributes.insert(pango::AttrFontDesc::new(&description));
                attributes
            });
        Self {
            context,
            description: had,
            scale,
            cell_width,
            cell_height,
            baseline: ascent,
            line,
            underline_top,
            strike_top,
            attributes,
            plain: Default::default(),
        }
    }

    /// Whether `widget` still has this type. A theme, zoom or scale change
    /// gives it another, and so does another screen.
    pub fn is_still(&self, widget: &impl IsA<gtk::Widget>) -> bool {
        self.description == widget.pango_context().font_description()
            && self.scale == screen_scale(widget) as f32
    }

    fn variant(style: &Style) -> usize {
        usize::from(style.bold()) + 2 * usize::from(style.italic())
    }

    /// Draw a run's text, with its row at the origin.
    pub fn draw_text(&self, snapshot: &gtk::Snapshot, run: &Run, ink: &gdk::RGBA) {
        if !run.starts.is_empty() && run.text.contains(boxes::is_ours) {
            let rest = self.draw_boxes(snapshot, run, ink);
            self.draw_glyphs(snapshot, &rest, ink);
        } else {
            self.draw_glyphs(snapshot, run, ink);
        }
    }

    /// Draw the lines and blocks in a run, and give back the rest of it.
    fn draw_boxes(&self, snapshot: &gtk::Snapshot, run: &Run, ink: &gdk::RGBA) -> Run {
        let screen = |size: f32| (size * self.scale).round();
        let cell = boxes::Cell {
            width: screen(self.cell_width),
            height: screen(self.cell_height),
            line: screen(self.line),
        };
        let mut rest = Run {
            text: String::with_capacity(run.text.len()),
            starts: Vec::with_capacity(run.starts.len()),
            ..run.clone()
        };
        // The same one several times over, from this cell.
        let mut last: Option<(char, u16, u16)> = None;
        let draw = |(character, from, count): (char, u16, u16)| {
            let x = f32::from(run.column + from) * cell.width;
            boxes::draw(snapshot, character, count, x, cell, ink);
        };
        // They are drawn in screen pixels.
        snapshot.save();
        snapshot.scale(1.0 / self.scale, 1.0 / self.scale);
        for (at, text) in run.characters() {
            let ours = text.chars().next().filter(|first| boxes::is_ours(*first));
            rest.starts.push((rest.text.len() as u32, at));
            rest.text.push_str(if ours.is_some() { " " } else { text });
            if let (Some((character, _, count)), Some(ours)) = (&mut last, ours)
                && *character == ours
            {
                *count += 1;
                continue;
            }
            last.take().map(draw);
            last = ours.map(|character| (character, at, 1));
        }
        last.map(draw);
        snapshot.restore();
        rest
    }

    fn draw_glyphs(&self, snapshot: &gtk::Snapshot, run: &Run, ink: &gdk::RGBA) {
        for piece in self.shape(run) {
            let x = f32::from(run.column + piece.cell) * self.cell_width;
            let at = graphene::Point::new(x, self.baseline);
            if let Some(node) = gsk::TextNode::new(&piece.font, &piece.glyphs, ink, &at) {
                snapshot.append_node(&node);
            }
        }
    }

    fn shape(&self, run: &Run) -> Vec<Piece> {
        if run.text.trim_matches(' ').is_empty() {
            return Vec::new();
        }
        let variant = Self::variant(&run.style);
        if run.starts.is_empty()
            && !may_join(&run.text)
            && let Some(piece) = self.shape_plain(&run.text, variant)
        {
            return vec![piece];
        }
        self.shape_any(run, variant)
    }

    /// Text of simple characters: one glyph each, looked up.
    fn shape_plain(&self, text: &str, variant: usize) -> Option<Piece> {
        let plain = self.plain[variant]
            .borrow_mut()
            .get_or_insert_with(|| self.make_plain(variant).map(Rc::new))
            .clone()?;
        let mut glyphs = pango::GlyphString::new();
        glyphs.set_size(text.len() as i32);
        for (byte, info) in text.bytes().zip(glyphs.glyph_info_mut()) {
            *info = (*plain.glyphs.get(usize::from(byte.wrapping_sub(b' ')))?)?;
        }
        for (index, cluster) in glyphs.log_clusters_mut().iter_mut().enumerate() {
            *cluster = index as i32;
        }
        Some(Piece {
            font: plain.font.clone(),
            glyphs,
            cell: 0,
        })
    }

    fn make_plain(&self, variant: usize) -> Option<Plain> {
        let mut font: Option<pango::Font> = None;
        let mut table = [None; 95];
        for (index, slot) in table.iter_mut().enumerate() {
            let text = char::from(b' ' + index as u8).to_string();
            let run = Run {
                width: 1,
                text,
                ..Run::default()
            };
            let mut pieces = self.shape_any(&run, variant);
            let [piece] = &mut pieces[..] else { continue };
            let [info] = piece.glyphs.glyph_info() else {
                continue;
            };
            // Only what the main font has: a font for one character is looked
            // up when it is needed.
            if *font.get_or_insert_with(|| piece.font.clone()) == piece.font {
                *slot = Some(*info);
            }
        }
        font.map(|font| Plain {
            font,
            glyphs: table,
        })
    }

    /// Any text, through Pango.
    fn shape_any(&self, run: &Run, variant: usize) -> Vec<Piece> {
        let text = run.text.as_str();
        let items = pango::itemize_with_base_dir(
            &self.context,
            pango::Direction::Ltr,
            text,
            0,
            text.len() as i32,
            &self.attributes[variant],
            None,
        );
        items
            .iter()
            .filter_map(|item| {
                let start = item.offset() as usize;
                let end = start + item.length() as usize;
                let mut glyphs = pango::GlyphString::new();
                pango::shape_full(
                    text.get(start..end)?,
                    Some(text),
                    item.analysis(),
                    &mut glyphs,
                );
                let cell = run.cell_of(start);
                let last_cell = if end == text.len() {
                    run.width
                } else {
                    run.cell_of(end)
                };
                self.fit(&mut glyphs, |offset| run.cell_of(start + offset), last_cell);
                Some(Piece {
                    font: item.analysis().font(),
                    glyphs,
                    cell,
                })
            })
            .collect()
    }

    /// Give each character's glyphs exactly its cells, in the middle of them.
    fn fit(&self, glyphs: &mut pango::GlyphString, cell_of: impl Fn(usize) -> u16, last: u16) {
        let clusters: Vec<usize> = glyphs
            .log_clusters()
            .iter()
            .map(|offset| *offset as usize)
            .collect();
        let infos = glyphs.glyph_info_mut();
        let mut from = 0;
        while from < clusters.len() {
            let to = clusters[from..]
                .iter()
                .position(|cluster| *cluster != clusters[from])
                .map_or(clusters.len(), |count| from + count);
            let start = cell_of(clusters[from]);
            let end = clusters.get(to).map_or(last, |next| cell_of(*next));
            let cells = f32::from(end.saturating_sub(start));
            let space = (cells * self.cell_width * SCALE) as i32;
            let natural: i32 = infos[from..to]
                .iter()
                .map(|info| info.geometry().width())
                .sum();
            let spare = space - natural;
            for info in &mut infos[from..to] {
                let geometry = info.geometry_mut();
                geometry.set_x_offset(geometry.x_offset() + spare / 2);
            }
            let geometry = infos[to - 1].geometry_mut();
            geometry.set_width(geometry.width() + spare);
            from = to;
        }
    }

    /// The lines under, through and over a run.
    pub fn draw_lines(
        &self,
        snapshot: &gtk::Snapshot,
        run: &Run,
        ink: &gdk::RGBA,
        under: &gdk::RGBA,
    ) {
        use gterm_engine::vt::Underline;

        let x = f32::from(run.column) * self.cell_width;
        let width = f32::from(run.width) * self.cell_width;
        let line = |top: f32, color: &gdk::RGBA| {
            snapshot.append_color(color, &graphene::Rect::new(x, top, width, self.line));
        };
        // Pieces of a line, each `on` long.
        let broken = |on: f32, off: f32| {
            let mut at = x;
            while at < x + width {
                let long = on.min(x + width - at);
                snapshot.append_color(
                    under,
                    &graphene::Rect::new(at, self.underline_top, long, self.line),
                );
                at += on + off;
            }
        };
        match run.style.underline {
            Underline::None => {}
            Underline::Single => line(self.underline_top, under),
            Underline::Double => {
                line(self.underline_top, under);
                line((self.underline_top - 2.0 * self.line).max(0.0), under);
            }
            Underline::Dotted => broken(self.line, self.line),
            Underline::Dashed => broken(self.cell_width * 0.4, self.cell_width * 0.2),
            Underline::Curly => self.draw_wave(snapshot, x, width, under),
        }
        if run.style.strikethrough() {
            line(self.strike_top, ink);
        }
        if run.style.overline() {
            line(0.0, ink);
        }
    }

    fn draw_wave(&self, snapshot: &gtk::Snapshot, x: f32, width: f32, color: &gdk::RGBA) {
        let step = self.cell_width / 2.0;
        let height = (2.0 * self.line).min(self.cell_height - self.underline_top);
        let middle = self.underline_top + height / 2.0;
        let path = gsk::PathBuilder::new();
        path.move_to(x, middle);
        for index in 0..(width / step).round() as usize {
            let from = x + index as f32 * step;
            let side = if index % 2 == 0 { -height } else { height };
            path.quad_to(from + step / 2.0, middle + side, from + step, middle);
        }
        snapshot.append_stroke(&path.to_path(), &gsk::Stroke::new(self.line), color);
    }
}

/// Screen pixels to one of GTK's, where `widget` is shown.
pub fn screen_scale(widget: &impl IsA<gtk::Widget>) -> f64 {
    widget
        .native()
        .and_then(|native| native.surface())
        .map_or(1.0, |surface| surface.scale())
}

/// Whether a font may draw two of these characters as one shape: `->`, `!=`,
/// `===`. Letters and digits keep to themselves in a font made for code.
fn may_join(text: &str) -> bool {
    let sign = |byte: u8| byte.is_ascii_punctuation();
    text.as_bytes()
        .windows(2)
        .any(|pair| sign(pair[0]) && sign(pair[1]))
}

/// Drawn lines, by what is in them. A line that scrolls up is still the same
/// line, though the library calls every row changed after a scroll.
#[derive(Default)]
pub struct Lines {
    known: HashMap<Vec<Run>, Option<gsk::RenderNode>>,
    used: HashMap<Vec<Run>, Option<gsk::RenderNode>>,
}

impl Lines {
    pub fn get(
        &mut self,
        runs: Vec<Run>,
        draw: impl FnOnce(&[Run]) -> Option<gsk::RenderNode>,
    ) -> Option<gsk::RenderNode> {
        if let Some(node) = self.used.get(&runs) {
            return node.clone();
        }
        let node = self.known.remove(&runs).unwrap_or_else(|| draw(&runs));
        self.used.insert(runs, node.clone());
        node
    }

    /// A frame is done: forget the lines it didn't use.
    pub fn frame_done(&mut self) {
        if !self.used.is_empty() {
            self.known = std::mem::take(&mut self.used);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn label() -> gtk::Label {
        let label = gtk::Label::new(None);
        let attributes = pango::AttrList::new();
        attributes.insert(pango::AttrFontDesc::new(
            &pango::FontDescription::from_string("Monospace 12"),
        ));
        label.set_attributes(Some(&attributes));
        label
            .pango_context()
            .set_font_description(&pango::FontDescription::from_string("Monospace 12"));
        label
    }

    /// A run whose characters have these widths.
    fn run(characters: &[(&str, u16)]) -> Run {
        let mut run = Run::default();
        for (text, cells) in characters {
            run.starts.push((run.text.len() as u32, run.width));
            run.text.push_str(text);
            run.width += cells;
        }
        run
    }

    fn plain(text: &str) -> Run {
        Run {
            width: text.len() as u16,
            text: text.to_string(),
            ..Run::default()
        }
    }

    /// The width of each piece, in cells.
    fn cells(kind: &Type, pieces: &[Piece]) -> Vec<f32> {
        pieces
            .iter()
            .map(|piece| piece.glyphs.width() as f32 / SCALE / kind.cell_width)
            .collect()
    }

    #[gtk::test]
    fn plain_text_is_looked_up_and_fills_its_cells() {
        let kind = Type::of(&label());
        assert!(kind.cell_width >= 1.0 && kind.cell_width.fract() == 0.0);
        assert!(kind.cell_height > kind.cell_width);
        let pieces = kind.shape(&plain("hello world 42"));
        assert_eq!(cells(&kind, &pieces), [14.0]);
        assert_eq!(pieces[0].glyphs.num_glyphs(), 14);
        // The same glyphs that Pango would choose.
        let shaped = kind.shape_any(&plain("hello world 42"), 0);
        let ids = |piece: &Piece| {
            piece
                .glyphs
                .glyph_info()
                .iter()
                .map(|info| info.glyph())
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(&pieces[0]), ids(&shaped[0]));
        assert!(kind.shape(&plain("     ")).is_empty(), "nothing to draw");
    }

    /// The ink of a T, row by row and column by column, and where GTK thinks it starts.
    fn drawn(kind: &Type, bold: bool, renderer: &gsk::GLRenderer) -> (Vec<Vec<f32>>, f32) {
        let piece = kind.shape_plain("T", usize::from(bold)).expect("a letter");
        let at = graphene::Point::new(0.0, kind.baseline);
        let white = gdk::RGBA::WHITE;
        let node = gsk::TextNode::new(&piece.font, &piece.glyphs, &white, &at).expect("ink");
        let (wide, high) = (kind.cell_width as usize, kind.cell_height as usize);
        let view = graphene::Rect::new(0.0, 0.0, wide as f32, high as f32);
        let picture = renderer.render_texture(&node, Some(&view));
        let mut bytes = vec![0; wide * high * 4];
        picture.download(&mut bytes, wide * 4);
        let ink = |pixel: &[u8]| f32::from(pixel[3]) / 255.0;
        let rows = bytes.chunks(wide * 4);
        let rows = rows.map(|row| row.chunks(4).map(ink).collect());
        (rows.collect(), node.bounds().y())
    }

    /// `look::whole_letters` says why this needs a test.
    #[gtk::test]
    fn a_letter_has_its_top_row() {
        crate::look::whole_letters(&gtk::Settings::default().expect("a display"));
        let label = label();
        let kind = Type::of(&label);
        let renderer = gsk::GLRenderer::new();
        renderer
            .realize_for_display(&label.display())
            .expect("OpenGL");
        for bold in [false, true] {
            let (rows, top) = drawn(&kind, bold, &renderer);
            // In most of its columns a T has only its bar.
            let mut columns: Vec<f32> = (0..rows[0].len())
                .map(|column| rows.iter().map(|row| row[column]).sum())
                .filter(|ink| *ink > 0.1)
                .collect();
            columns.sort_by(f32::total_cmp);
            let bar = columns[columns.len() / 2];
            assert!(bar > 0.9, "bold {bold}: the bar has {bar} of a pixel");
            // What is above would stay when the letter goes.
            let above = rows[..top as usize].iter().flatten().sum::<f32>();
            assert_eq!(above, 0.0, "bold {bold}: ink above {top}");
        }
        renderer.unrealize();
    }

    #[gtk::test]
    fn signs_go_through_the_font_for_its_ligatures() {
        assert!(may_join("a -> b") && may_join("!="));
        assert!(!may_join("a - b") && !may_join("ls") && !may_join("-"));
        let kind = Type::of(&label());
        let pieces = kind.shape(&plain("a -> b != c"));
        assert_eq!(cells(&kind, &pieces).iter().sum::<f32>(), 11.0);
    }

    #[gtk::test]
    fn wide_and_joined_characters_take_the_cells_they_were_given() {
        let kind = Type::of(&label());
        let run = run(&[
            ("a", 1),
            ("日", 2),
            ("本", 2),
            ("👩\u{200d}🔬", 2),
            ("e\u{301}", 1),
            ("b", 1),
        ]);
        let pieces = kind.shape(&run);
        assert_eq!(cells(&kind, &pieces).iter().sum::<f32>(), 9.0);
        // Each piece starts on the cell where its text does.
        let mut next = 0.0;
        for (piece, width) in pieces.iter().zip(cells(&kind, &pieces)) {
            assert_eq!(f32::from(piece.cell), next);
            next += width;
        }
    }

    #[gtk::test]
    fn a_font_change_is_noticed() {
        let label = label();
        let kind = Type::of(&label);
        assert!(kind.is_still(&label));
        label
            .pango_context()
            .set_font_description(&pango::FontDescription::from_string("Monospace 20"));
        assert!(!kind.is_still(&label));
        assert!(Type::of(&label).cell_width > kind.cell_width);
    }

    #[gtk::test]
    fn a_line_is_drawn_once_while_it_is_on_screen() {
        let mut lines = Lines::default();
        let mut drawn = 0;
        let mut show = |lines: &mut Lines, text: &str| {
            lines.get(vec![plain(text)], |_| {
                drawn += 1;
                None
            });
        };
        show(&mut lines, "one");
        show(&mut lines, "two");
        show(&mut lines, "one");
        lines.frame_done();
        show(&mut lines, "two");
        lines.frame_done();
        show(&mut lines, "two");
        show(&mut lines, "one");
        assert_eq!(drawn, 3, "one left the screen, so it was drawn again");
    }
}
