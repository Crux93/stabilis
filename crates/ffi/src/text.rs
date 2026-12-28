// SPDX-License-Identifier: GPL-3.0-or-later
//! Text for the strip across the picture on Windows and Linux, where a program cannot count on
//! any font: Inter Display 4.1 is built in (unchanged files of the release at
//! <https://github.com/rsms/inter>, SIL Open Font License, see `fonts/`). On macOS the plugin draws
//! the same strip with CoreText (`ofx/shell/banner.cpp`); sizes and line breaks look alike.

use std::ffi::{CStr, c_char, c_int};

use ab_glyph::{Font, FontRef, GlyphId, InvalidFont, PxScaleFont, ScaleFont, point};

use crate::{Error, guarded};

const REGULAR: &[u8] = include_bytes!("../fonts/InterDisplay-Regular.ttf");
const BOLD: &[u8] = include_bytes!("../fonts/InterDisplay-Bold.ttf");

/// Largest text size, margin and padding in pixels, far above what a picture needs.
const LARGEST: f64 = 4096.0;

/// How much of every pixel the ink covers, top row first.
struct Canvas<'a> {
    width: usize,
    coverage: &'a mut [u8],
}

/// The built-in font in one weight and size.
struct Face {
    font: PxScaleFont<FontRef<'static>>,
    /// Added to the width of every letter, pixels.
    spacing: f32,
}

impl Face {
    /// `size` is the size of the em square in pixels, as in CoreText.
    fn new(data: &'static [u8], size: f32) -> Result<Self, InvalidFont> {
        let font = FontRef::try_from_slice(data)?;
        let em = font.units_per_em().ok_or(InvalidFont)?;
        let scale = size * font.height_unscaled() / em;
        Ok(Self {
            font: font.into_scaled(scale),
            // The font is made for large text and too tight in small sizes. With this, lines are
            // as long as those of CoreText (within 3% from 5 to 60 px)
            spacing: size * (0.1 * (1.0 - size / 22.0)).max(-0.01),
        })
    }

    /// Height of a line in whole pixels, so that all lines of a text look alike.
    fn line_height(&self) -> f32 {
        self.font.height().round()
    }

    fn glyph(&self, c: char) -> GlyphId {
        match self.font.glyph_id(c) {
            GlyphId(0) => self.font.glyph_id('?'), // the font lacks it
            id => id,
        }
    }

    fn advance(&self, id: GlyphId) -> f32 {
        self.font.h_advance(id) + self.spacing
    }

    /// Splits off the first line that is at most `width` pixels wide.
    fn first_line<'t>(&self, text: &'t str, width: f32) -> (&'t str, &'t str) {
        let mut x = 0.0;
        let mut word = None; // where the last word starts
        for (at, c) in text.char_indices() {
            if c == '\n' {
                return (&text[..at], &text[at + 1..]);
            }
            x += self.advance(self.glyph(c));
            if c == ' ' {
                word = Some(at + 1);
            } else if x > width && at > 0 {
                // A word that is longer than the line is broken
                return text.split_at(word.unwrap_or(at));
            }
        }
        (text, "")
    }

    /// Draws a line of text whose upper left corner is at (`x`, `top`).
    fn draw(&self, line: &str, mut x: f32, top: f32, canvas: &mut Canvas) {
        // Letters stand on whole pixels, which keeps their feet sharp
        let baseline = (top + self.font.ascent()).round();
        for c in line.chars() {
            let id = self.glyph(c);
            let glyph = id.with_scale_and_position(self.font.scale(), point(x, baseline));
            x += self.advance(id);
            let Some(outline) = self.font.outline_glyph(glyph) else {
                continue; // a space
            };
            let corner = outline.px_bounds().min;
            outline.draw(|dx, dy, ink| {
                let (x, y) = (
                    corner.x as i64 + i64::from(dx),
                    corner.y as i64 + i64::from(dy),
                );
                let (Ok(x), Ok(y)) = (usize::try_from(x), usize::try_from(y)) else {
                    return;
                };
                if x < canvas.width
                    && let Some(pixel) = canvas.coverage.get_mut(y * canvas.width + x)
                {
                    *pixel = (f32::from(*pixel) + ink * 255.0).round().min(255.0) as u8;
                }
            });
        }
    }
}

/// Draws `title` and below it `message`; returns the height that they need. Lines that do not fit
/// completely are left out.
fn draw(
    title: &str,
    message: &str,
    (size, margin, pad): (f32, f32, f32),
    canvas: &mut Canvas,
) -> Result<usize, InvalidFont> {
    canvas.coverage.fill(0);
    let rows = canvas.coverage.len() / canvas.width;
    let width = (canvas.width as f32 - 2.0 * margin).max(1.0);
    let mut top = pad;
    for (text, face) in [
        (title, Face::new(BOLD, size)?),
        (message, Face::new(REGULAR, size * 0.8)?),
    ] {
        let text = text.replace(|c: char| c.is_control() && c != '\n', " ");
        let mut rest = text.as_str();
        while !rest.is_empty() {
            let bottom = top + face.line_height();
            if bottom + pad > rows as f32 {
                return Ok(rows);
            }
            let (line, next) = face.first_line(rest, width);
            face.draw(line, margin, top, canvas);
            (top, rest) = (bottom, next);
        }
    }
    Ok(((top + pad).ceil() as usize).min(rows))
}

/// Text for the strip across the picture, drawn with a font that is built into the engine:
/// `title` bold and `size` pixels high, below it `message` in a regular font of 0.8 × `size`.
/// A "\n" starts a new line and long lines are wrapped between words. Keeps `margin` free on the
/// left and right and `pad` above and below. Writes how much of every pixel the ink covers
/// (0–255) to `coverage`, `width` bytes per row, top row first, without gaps. Returns the height
/// that is needed, in rows; a longer text is cut off at `max_height`. Returns 0 if nothing can
/// be drawn.
///
/// # Safety
/// `title` and `message` must be NUL-terminated strings or NULL (no text), and `coverage` must
/// hold `len` bytes.
#[allow(clippy::too_many_arguments)]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn stabilis_text_strip(
    title: *const c_char,
    message: *const c_char,
    width: c_int,
    max_height: c_int,
    size: f64,
    margin: f64,
    pad: f64,
    coverage: *mut u8,
    len: usize,
) -> c_int {
    guarded(0, || {
        let (width, rows) = (width.max(0) as usize, max_height.max(0) as usize);
        let pixels = width.saturating_mul(rows);
        if coverage.is_null()
            || pixels == 0
            || len < pixels
            || !(1.0..=LARGEST).contains(&size)
            || ![margin, pad].iter().all(|v| (0.0..=LARGEST).contains(v))
        {
            return Err("bad argument".into());
        }
        let text = |s: *const c_char| {
            if s.is_null() {
                return String::new();
            }
            unsafe { CStr::from_ptr(s) }.to_string_lossy().into_owned()
        };
        let (title, message) = (text(title), text(message));
        if title.is_empty() && message.is_empty() {
            return Ok(0);
        }
        let mut canvas = Canvas {
            width,
            coverage: unsafe { std::slice::from_raw_parts_mut(coverage, pixels) },
        };
        let sizes = (size as f32, margin as f32, pad as f32);
        let height =
            draw(&title, &message, sizes, &mut canvas).map_err(|e| Error::from(e.to_string()))?;
        Ok(height as c_int) // at most `max_height`
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::CString;

    /// Height and coverage of a strip for a picture of this height, as banner_engine.cpp asks for it.
    fn strip(title: &str, message: &str, width: usize, picture: usize) -> (usize, Vec<u8>) {
        let size = (picture as f64 * 0.026).max(6.0);
        let mut coverage = vec![1; width * (picture / 3)];
        let (title, message) = (CString::new(title).unwrap(), CString::new(message).unwrap());
        let height = unsafe {
            stabilis_text_strip(
                title.as_ptr(),
                message.as_ptr(),
                width as c_int,
                (picture / 3) as c_int,
                size,
                size,
                size * 0.6,
                coverage.as_mut_ptr(),
                coverage.len(),
            )
        };
        (height as usize, coverage)
    }

    const TITLE: &str = "Stabilis: this clip is not stabilized";
    const MESSAGE: &str = "The timeline has a different shape than this clip. Use a timeline with \
         the aspect ratio of the clip.\n20–25 mm · 1920×1080 → 12°";

    #[test]
    fn text_stays_inside_its_margins() {
        for (width, picture) in [(480, 270), (1920, 1080), (3840, 2160), (608, 1080)] {
            let (height, coverage) = strip(TITLE, MESSAGE, width, picture);
            let size = picture as f64 * 0.026;
            let ink: Vec<_> = (0..coverage.len())
                .filter(|&i| coverage[i] > 0)
                .map(|i| ((i % width) as f64, (i / width) as f64))
                .collect();
            assert!(coverage.contains(&255), "{width}");
            // a letter may reach a pixel beyond its own width
            let (left, right) = (size - 2.0, width as f64 - size + 1.0);
            assert!(ink.iter().all(|&(x, _)| x > left && x < right), "{width}");
            let (top, bottom) = (size * 0.6 - 1.0, height as f64 - size * 0.6);
            assert!(ink.iter().all(|&(_, y)| y > top && y < bottom), "{width}");
        }
    }

    #[test]
    fn long_lines_are_wrapped_between_words_and_long_words_are_broken() {
        let face = Face::new(REGULAR, 20.0).unwrap();
        let lines = |text: &str, width| {
            let (mut lines, mut rest) = (Vec::new(), text.to_owned());
            while !rest.is_empty() {
                let (line, next) = face.first_line(&rest, width);
                lines.push(line.to_owned());
                rest = next.to_owned();
            }
            lines
        };
        assert_eq!(lines("one two\nthree", 500.0), ["one two", "three"]);
        assert_eq!(lines("one two  three", 90.0), ["one two  ", "three"]);
        let broken = lines("a Löwenzahnwiese", 60.0);
        assert!(broken.len() > 3 && broken[0] == "a ", "{broken:?}");
        assert_eq!(broken.concat(), "a Löwenzahnwiese");
        assert_eq!(lines("→ä", 0.0), ["→", "ä"]);
    }

    #[test]
    fn a_text_that_is_too_long_is_cut_off() {
        let (short, _) = strip(TITLE, "one", 480, 270);
        let (height, coverage) = strip(TITLE, &"word ".repeat(2000), 480, 270);
        assert!(short < 90 && height == 90);
        assert!(coverage[89 * 480..].iter().all(|&c| c == 0));
    }

    #[test]
    fn the_font_has_the_letters_of_the_messages() {
        let letters = "AZaz09ĄĆĘŁŃÓŚŹŻąćęłńóśźżÄÖÜßéèêëíñçøåæœşğřůž.,:;!?&%()+-/<>=–—·…“”‘’\"'×→°±";
        for data in [REGULAR, BOLD] {
            let face = Face::new(data, 20.0).unwrap();
            for c in letters.chars().filter(|&c| c != '?') {
                assert_ne!(face.glyph(c), face.glyph('?'), "{c}");
            }
        }
        // others are drawn as a question mark
        assert_eq!(strip("映像\t", "", 480, 270), strip("?? ", "", 480, 270));
    }

    #[test]
    fn odd_input_is_no_problem() {
        let draw = |text: *const c_char, width, rows, size, margin, pad, len| {
            let mut coverage = vec![7; 100_000];
            let to = coverage.as_mut_ptr();
            let height =
                unsafe { stabilis_text_strip(text, text, width, rows, size, margin, pad, to, len) };
            assert!((0..=rows.max(0)).contains(&height));
            assert!(coverage[len..].iter().all(|&c| c == 7));
            height
        };
        let text = c"Text \xff\xfe \x01 \xc4".as_ptr();
        assert!(draw(text, 200, 100, 10.0, 10.0, 6.0, 20_000) > 0);
        for (width, rows) in [(1, 1), (1, 1000), (3, 40), (100_000, 1), (2, 50_000)] {
            for size in [1.0, 9.0, 60.0, 4096.0] {
                draw(text, width, rows, size, size, size * 0.6, 100_000);
            }
        }
        // nothing to draw, or nothing to draw it on
        assert_eq!(draw(std::ptr::null(), 200, 100, 10.0, 10.0, 6.0, 20_000), 0);
        assert_eq!(draw(c"".as_ptr(), 200, 100, 10.0, 10.0, 6.0, 20_000), 0);
        assert_eq!(draw(text, 200, 100, 10.0, 10.0, 6.0, 19_999), 0);
        for (width, rows) in [(0, 100), (200, 0), (-5, 100), (c_int::MAX, c_int::MAX)] {
            assert_eq!(draw(text, width, rows, 10.0, 10.0, 6.0, 20_000), 0);
        }
        for odd in [f64::NAN, f64::INFINITY, -1.0, 1e300] {
            assert_eq!(draw(text, 200, 100, odd, 10.0, 6.0, 20_000), 0);
            assert_eq!(draw(text, 200, 100, 10.0, odd, 6.0, 20_000), 0);
            assert_eq!(draw(text, 200, 100, 10.0, 10.0, odd, 20_000), 0);
        }
        let no_buffer = std::ptr::null_mut();
        let height = unsafe {
            stabilis_text_strip(text, text, 200, 100, 10.0, 10.0, 6.0, no_buffer, 20_000)
        };
        assert_eq!(height, 0);
    }
}
