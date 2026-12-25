// SPDX-License-Identifier: GPL-3.0-or-later
// Copied from gimbal-text bdf9adb crates/gt-ui/src/look/terminal.rs
//! The terminal's colours, from the same theme roles as the syntax colours.
//!
//! A program names its colours: red for an error, green for an added line. So
//! the names keep their hues, and the theme gives everything else: how vivid
//! and how light they are, its own error and warning colours, and its accent in
//! place of the name nearest to it. Each is then moved until it can be read on
//! the background.

use super::scheme::{AA_CONTRAST, Rgb, Theme, readable_fill};

/// The hues the colour names mean, in degrees.
const GREEN: f64 = 135.0;
const CYAN: f64 = 187.0;
const BLUE: f64 = 218.0;
const MAGENTA: f64 = 300.0;

/// Grey text that is meant to stand back still has to be seen.
const DIM_CONTRAST: f64 = 3.0;

/// Everything the terminal tile paints with.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Inks {
    pub foreground: Rgb,
    pub background: Rgb,
    pub accent: Rgb,
    pub error: Rgb,
    /// Behind selected text, as in the command box.
    pub selection: Rgb,
    /// The 16 colours programs know by number.
    pub ansi: [Rgb; 16],
}

/// Make them for `theme`, on `background` with `foreground` text. The reading
/// colours pass their own two.
pub fn inks(theme: &Theme, background: Rgb, foreground: Rgb) -> Inks {
    let readable = |color: Rgb| color.with_contrast(background, AA_CONTRAST);
    let (accent_hue, saturation, lightness) = theme.accent.to_hsl();
    // A grey accent would make every name look the same.
    let (saturation, lightness) = (saturation.clamp(0.4, 0.9), lightness.clamp(0.4, 0.75));
    let named = |hue: f64| Rgb::from_hsl(hue, saturation, lightness);

    let mut colors = [
        theme.error_bg,
        named(GREEN),
        theme.warning_bg,
        named(BLUE),
        named(MAGENTA),
        named(CYAN),
    ];
    // The accent stands in for the nearest name, unless it is far from all of
    // them, or as good as grey.
    let (_, accent_saturation, _) = theme.accent.to_hsl();
    let nearest = [(1, GREEN), (3, BLUE), (4, MAGENTA), (5, CYAN)]
        .into_iter()
        .map(|(index, hue)| (index, hue_distance(hue, accent_hue)))
        .min_by(|a, b| a.1.total_cmp(&b.1));
    if let Some((index, distance)) = nearest
        && distance <= 40.0
        && accent_saturation >= 0.25
    {
        colors[index] = theme.accent;
    }

    // "Black" is the dark end whichever way round the theme is.
    let (dark, light) = if background.relative_luminance() < foreground.relative_luminance() {
        (background, foreground)
    } else {
        (foreground, background)
    };
    let mut ansi = [dark; 16];
    ansi[0] = dark.mix(light, 0.88);
    ansi[7] = light.mix(dark, 0.8);
    ansi[8] = dark
        .mix(light, 0.55)
        .with_contrast(background, DIM_CONTRAST);
    ansi[15] = light;
    for (index, color) in colors.into_iter().enumerate() {
        ansi[1 + index] = readable(color);
        ansi[9 + index] = readable(readable(color).mix(foreground, 0.7));
    }
    Inks {
        foreground,
        background,
        accent: readable(theme.accent),
        error: readable(theme.error_bg),
        selection: readable_fill(background, theme.accent_bg, 0.45, foreground),
        ansi,
    }
}

fn hue_distance(a: f64, b: f64) -> f64 {
    let apart = (a - b).rem_euclid(360.0);
    apart.min(360.0 - apart)
}

impl Inks {
    /// As the library takes them. Colours 16 to 255 are the fixed cube and
    /// greys every terminal has.
    pub fn colors(&self) -> gterm_engine::vt::Colors {
        let byte = |value: f64| (value.clamp(0.0, 1.0) * 255.0).round() as u8;
        let convert = |color: Rgb| gterm_engine::vt::Rgb {
            r: byte(color.r),
            g: byte(color.g),
            b: byte(color.b),
        };
        let mut palette = [gterm_engine::vt::Rgb::default(); 256];
        for (slot, color) in palette.iter_mut().zip(self.ansi) {
            *slot = convert(color);
        }
        let step = |level: usize| if level == 0 { 0 } else { 55 + 40 * level as u8 };
        for (index, slot) in palette[16..232].iter_mut().enumerate() {
            *slot = gterm_engine::vt::Rgb {
                r: step(index / 36),
                g: step(index / 6 % 6),
                b: step(index % 6),
            };
        }
        for (index, slot) in palette[232..].iter_mut().enumerate() {
            let grey = 8 + 10 * index as u8;
            *slot = gterm_engine::vt::Rgb {
                r: grey,
                g: grey,
                b: grey,
            };
        }
        gterm_engine::vt::Colors {
            foreground: convert(self.foreground),
            background: convert(self.background),
            cursor: convert(self.foreground),
            palette,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::look::scheme;

    fn hex(text: &str) -> Rgb {
        Rgb::from_hex(text).expect("a colour")
    }

    /// Noctalia's purple theme, the two built-in ones, and a grey accent.
    fn themes() -> Vec<Theme> {
        let purple = Theme {
            fg: hex("#f2f2f3"),
            bg: hex("#17122b"),
            accent: hex("#7d67e4"),
            accent_bg: hex("#7d67e4"),
            error_bg: hex("#fd4663"),
            warning_bg: hex("#e5a50a"),
        };
        let grey = Theme {
            accent: hex("#888888"),
            ..purple
        };
        vec![
            purple,
            grey,
            scheme::fallback(true),
            scheme::fallback(false),
        ]
    }

    #[test]
    fn every_named_colour_can_be_read_on_every_background() {
        for theme in themes() {
            for (background, foreground) in [
                (theme.bg, theme.fg),
                (hex("#353535"), hex("#ffffff")),
                (hex("#ffffff"), hex("#111111")),
            ] {
                let inks = inks(&theme, background, foreground);
                for index in (1..=6).chain(9..=14) {
                    let ratio = inks.ansi[index].contrast_ratio(background);
                    assert!(ratio >= AA_CONTRAST - 0.01, "{index}: {ratio:.2}");
                }
                let dim = inks.ansi[8].contrast_ratio(background);
                assert!(dim >= DIM_CONTRAST - 0.01, "{dim:.2}");
                assert!(inks.accent.contrast_ratio(background) >= AA_CONTRAST - 0.01);
                assert!(inks.error.contrast_ratio(background) >= AA_CONTRAST - 0.01);
                // Selected text can be read, and seen to be selected.
                assert!(inks.selection.contrast_ratio(foreground) >= AA_CONTRAST);
                let seen = inks.selection.contrast_ratio(background);
                assert!(seen >= 1.2, "{seen:.2}");
            }
        }
    }

    #[test]
    fn red_stays_red_and_green_stays_green() {
        for theme in themes() {
            let ansi = inks(&theme, theme.bg, theme.fg).ansi;
            for shift in [0, 8] {
                let red = ansi[1 + shift];
                assert!(red.r > red.g && red.r > red.b, "{red:?}");
                let green = ansi[2 + shift];
                assert!(green.g > green.r && green.g > green.b, "{green:?}");
                let blue = ansi[4 + shift];
                assert!(blue.b > blue.r && blue.b > blue.g, "{blue:?}");
            }
        }
    }

    #[test]
    fn the_accent_takes_the_nearest_name_and_grey_takes_none() {
        let theme = themes()[0];
        let ansi = inks(&theme, theme.bg, theme.fg).ansi;
        let readable = theme.accent.with_contrast(theme.bg, AA_CONTRAST);
        assert_eq!(ansi[4], readable, "purple is nearest to blue");
        let grey = themes()[1];
        let ansi = inks(&grey, grey.bg, grey.fg).ansi;
        let hues: Vec<f64> = (1..=6).map(|index| ansi[index].to_hsl().1).collect();
        assert!(hues.iter().all(|saturation| *saturation > 0.3), "{hues:?}");
    }

    #[test]
    fn black_is_dark_and_white_is_light_in_both_kinds_of_theme() {
        for theme in themes() {
            let ansi = inks(&theme, theme.bg, theme.fg).ansi;
            let light = |index: usize| ansi[index].relative_luminance();
            assert!(light(0) < light(8) && light(8) < light(7), "{ansi:?}");
            assert!(light(7) <= light(15));
        }
    }

    #[test]
    fn the_other_240_colours_are_the_standard_ones() {
        let theme = themes()[0];
        let palette = inks(&theme, theme.bg, theme.fg).colors().palette;
        let at = |index: usize| (palette[index].r, palette[index].g, palette[index].b);
        assert_eq!(at(16), (0, 0, 0));
        assert_eq!(at(21), (0, 0, 255));
        assert_eq!(at(208), (255, 135, 0));
        assert_eq!(at(231), (255, 255, 255));
        assert_eq!(at(232), (8, 8, 8));
        assert_eq!(at(255), (238, 238, 238));
    }
}
