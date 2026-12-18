//! Glyphs as coverage bitmaps, and where they come from: a system font
//! rasterised at run time (`crate::gdi` on Windows; nothing of a font is
//! shipped), or the built-in 5x7 dot font, which needs nothing and is what
//! tests and other platforms get.
//!
//! The ASCII range is baked into the atlas up front. Anything else — the
//! Chinese of this edition above all — is rasterised the first time it is
//! drawn and kept in the atlas's cache, so a page can hold any character
//! the system font has without shipping a glyph table.

use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, Mutex};

/// The faces the menu uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Face {
    /// The wordmark: a heavy sans (Segoe UI Black on Windows).
    Display,
    /// Row text and the search field.
    Body,
    /// Section bar, chips, hints (semibold).
    Bold,
}

/// One character's picture: `alpha` is `width * height` coverage bytes
/// (0 to 255); `left` and `top` place its top-left corner from the pen
/// position on the baseline (`top` upwards).
#[derive(Clone, Debug, Default)]
pub struct Glyph {
    pub width: u32,
    pub height: u32,
    pub left: i32,
    pub top: i32,
    pub advance: i32,
    pub alpha: Vec<u8>,
}

impl Glyph {
    /// A picture that covers nothing: drawn as a gap, but still advances.
    fn blank(advance: i32) -> Glyph {
        Glyph {
            advance,
            ..Glyph::default()
        }
    }

    fn is_blank(&self) -> bool {
        self.alpha.is_empty() || self.width == 0 || self.height == 0
    }
}

/// Draws one character the atlas does not hold yet (Chinese, and any other
/// letter outside ASCII), at the face and size the atlas was made for.
pub trait GlyphRaster: Send + Sync {
    fn glyph(&self, c: char) -> Option<Glyph>;
}

/// A face at one size: the printable ASCII characters, then whatever else
/// has been asked for since.
#[derive(Default)]
pub struct Atlas {
    /// Characters 32 to 126, in order.
    pub glyphs: Vec<Arc<Glyph>>,
    /// Above and below the baseline, in pixels.
    pub ascent: i32,
    pub descent: i32,
    /// Where letters outside ASCII come from; `None` (the dot font) has none.
    source: Option<Arc<dyn GlyphRaster>>,
    /// Letters asked for before, by character.
    cache: Mutex<HashMap<char, Arc<Glyph>>>,
}

impl fmt::Debug for Atlas {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Atlas")
            .field("glyphs", &self.glyphs.len())
            .field("cached", &self.cache.lock().map(|c| c.len()).unwrap_or(0))
            .field("ascent", &self.ascent)
            .field("descent", &self.descent)
            .finish()
    }
}

impl Atlas {
    /// An atlas of `glyphs` (ASCII 32 to 126) that takes every other letter
    /// from `source`.
    pub fn new(
        glyphs: Vec<Glyph>,
        ascent: i32,
        descent: i32,
        source: Option<Arc<dyn GlyphRaster>>,
    ) -> Atlas {
        Atlas {
            glyphs: glyphs.into_iter().map(Arc::new).collect(),
            ascent,
            descent,
            source,
            cache: Mutex::new(HashMap::new()),
        }
    }

    fn ascii(&self, c: char) -> Option<Arc<Glyph>> {
        let i = (c as u32).checked_sub(32)?;
        self.glyphs.get(i as usize).cloned()
    }

    /// The glyph of `c`; `?` for one it cannot draw.
    ///
    /// A letter outside ASCII is rasterised on first use and kept, so this
    /// takes the atlas's cache lock for it.
    pub fn glyph(&self, c: char) -> Option<Arc<Glyph>> {
        if c.is_ascii() {
            return self.ascii(c).or_else(|| self.ascii('?'));
        }
        if let Ok(cache) = self.cache.lock()
            && let Some(g) = cache.get(&c)
        {
            return Some(g.clone());
        }
        let Some(source) = &self.source else {
            return self.ascii('?');
        };
        match source.glyph(c).filter(|g| !g.is_blank()) {
            Some(g) => {
                let g = Arc::new(g);
                if let Ok(mut cache) = self.cache.lock() {
                    cache.insert(c, g.clone());
                }
                Some(g)
            }
            // A letter the font has not got: a gap the width of a space, so
            // text keeps its shape instead of turning into a row of `?`.
            None => Some(Arc::new(self.space())),
        }
    }

    /// A space: the width to leave for a letter nothing can draw.
    fn space(&self) -> Glyph {
        self.ascii(' ')
            .map(|g| (*g).clone())
            .unwrap_or(Glyph::blank(self.ascent / 2))
    }

    /// How far the pen moves for `c`.
    pub fn advance(&self, c: char) -> i32 {
        self.glyph(c).map(|g| g.advance).unwrap_or(0)
    }

    /// How wide `text` is.
    pub fn measure(&self, text: &str) -> i32 {
        self.measure_tracking(text, 0)
    }

    /// How wide `text` is with `tracking` extra pixels between glyphs.
    pub fn measure_tracking(&self, text: &str, tracking: i32) -> i32 {
        let mut n = 0i32;
        let mut w = 0i32;
        for c in text.chars() {
            if let Some(g) = self.glyph(c) {
                if n > 0 {
                    w += tracking;
                }
                w += g.advance;
                n += 1;
            }
        }
        w
    }

    /// The height of a line: ascent and descent.
    pub fn height(&self) -> i32 {
        self.ascent + self.descent
    }
}

/// Makes atlases.
pub trait FontSource {
    /// `face` with `px` pixels from the top of the tallest letters to the
    /// bottom of the lowest (the em height).
    fn atlas(&self, face: Face, px: u32) -> Atlas;
}

/// The built-in dot font, scaled to whole dots; Display and Bold are the heavier face.
pub struct Dots;

impl FontSource for Dots {
    fn atlas(&self, face: Face, px: u32) -> Atlas {
        // Seven dots of letter and two below, in an em of ten.
        let dot = (px / 10).max(1);
        let bold = face != Face::Body;
        let glyphs = (32u8..=126)
            .map(|c| {
                let rows = dots(c);
                let extra = u32::from(bold);
                let (w, h) = ((5 + extra) * dot, 7 * dot);
                let mut alpha = vec![0u8; (w * h) as usize];
                for (y, row) in rows.iter().enumerate() {
                    for x in 0..5u32 {
                        if row >> (4 - x) & 1 == 0 {
                            continue;
                        }
                        for bx in 0..=extra {
                            for dy in 0..dot {
                                for dx in 0..dot {
                                    let px = (x + bx) * dot + dx;
                                    let py = y as u32 * dot + dy;
                                    alpha[(py * w + px) as usize] = 255;
                                }
                            }
                        }
                    }
                }
                Glyph {
                    width: w,
                    height: h,
                    left: 0,
                    top: 7 * dot as i32,
                    advance: ((6 + extra) * dot) as i32,
                    alpha,
                }
            })
            .collect();
        // No source: a letter outside ASCII has no picture, and `glyph`
        // answers `?` for it.
        Atlas::new(glyphs, 8 * dot as i32, 2 * dot as i32, None)
    }
}

/// Seven rows of five dots, the leftmost the highest bit; small letters
/// are drawn as capitals.
#[rustfmt::skip]
fn dots(c: u8) -> [u8; 7] {
    match c.to_ascii_uppercase() {
        b'0' => [0b01110, 0b10001, 0b10011, 0b10101, 0b11001, 0b10001, 0b01110],
        b'1' => [0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110],
        b'2' => [0b01110, 0b10001, 0b00001, 0b00110, 0b01000, 0b10000, 0b11111],
        b'3' => [0b11110, 0b00001, 0b00001, 0b01110, 0b00001, 0b00001, 0b11110],
        b'4' => [0b00010, 0b00110, 0b01010, 0b10010, 0b11111, 0b00010, 0b00010],
        b'5' => [0b11111, 0b10000, 0b11110, 0b00001, 0b00001, 0b10001, 0b01110],
        b'6' => [0b00110, 0b01000, 0b10000, 0b11110, 0b10001, 0b10001, 0b01110],
        b'7' => [0b11111, 0b00001, 0b00010, 0b00010, 0b00100, 0b00100, 0b00100],
        b'8' => [0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110],
        b'9' => [0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b00010, 0b01100],
        b'A' => [0b00100, 0b01010, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001],
        b'B' => [0b11110, 0b10001, 0b10001, 0b11110, 0b10001, 0b10001, 0b11110],
        b'C' => [0b01111, 0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b01111],
        b'D' => [0b11110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b11110],
        b'E' => [0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b11111],
        b'F' => [0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b10000],
        b'G' => [0b01111, 0b10000, 0b10000, 0b10011, 0b10001, 0b10001, 0b01111],
        b'H' => [0b10001, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001],
        b'I' => [0b01110, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110],
        b'J' => [0b00111, 0b00010, 0b00010, 0b00010, 0b00010, 0b10010, 0b01100],
        b'K' => [0b10001, 0b10010, 0b10100, 0b11000, 0b10100, 0b10010, 0b10001],
        b'L' => [0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b11111],
        b'M' => [0b10001, 0b11011, 0b10101, 0b10101, 0b10001, 0b10001, 0b10001],
        b'N' => [0b10001, 0b11001, 0b11001, 0b10101, 0b10011, 0b10011, 0b10001],
        b'O' => [0b01110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110],
        b'P' => [0b11110, 0b10001, 0b10001, 0b11110, 0b10000, 0b10000, 0b10000],
        b'Q' => [0b01110, 0b10001, 0b10001, 0b10001, 0b10101, 0b10010, 0b01101],
        b'R' => [0b11110, 0b10001, 0b10001, 0b11110, 0b10100, 0b10010, 0b10001],
        b'S' => [0b01111, 0b10000, 0b10000, 0b01110, 0b00001, 0b00001, 0b11110],
        b'T' => [0b11111, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100],
        b'U' => [0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110],
        b'V' => [0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01010, 0b00100],
        b'W' => [0b10001, 0b10001, 0b10001, 0b10101, 0b10101, 0b11011, 0b10001],
        b'X' => [0b10001, 0b10001, 0b01010, 0b00100, 0b01010, 0b10001, 0b10001],
        b'Y' => [0b10001, 0b10001, 0b01010, 0b00100, 0b00100, 0b00100, 0b00100],
        b'Z' => [0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b10000, 0b11111],
        b'.' => [0, 0, 0, 0, 0, 0b01100, 0b01100],
        b',' => [0, 0, 0, 0, 0b01100, 0b00100, 0b01000],
        b':' => [0, 0b01100, 0b01100, 0, 0b01100, 0b01100, 0],
        b'/' => [0b00001, 0b00010, 0b00010, 0b00100, 0b01000, 0b01000, 0b10000],
        b'-' => [0, 0, 0, 0b11111, 0, 0, 0],
        b'+' => [0, 0b00100, 0b00100, 0b11111, 0b00100, 0b00100, 0],
        b'<' => [0b00010, 0b00100, 0b01000, 0b10000, 0b01000, 0b00100, 0b00010],
        b'>' => [0b01000, 0b00100, 0b00010, 0b00001, 0b00010, 0b00100, 0b01000],
        b'(' => [0b00010, 0b00100, 0b01000, 0b01000, 0b01000, 0b00100, 0b00010],
        b')' => [0b01000, 0b00100, 0b00010, 0b00010, 0b00010, 0b00100, 0b01000],
        b'%' => [0b11001, 0b11010, 0b00010, 0b00100, 0b01000, 0b01011, 0b10011],
        b'\'' => [0b00100, 0b00100, 0b01000, 0, 0, 0, 0],
        b'!' => [0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0, 0b00100],
        b'?' => [0b01110, 0b10001, 0b00001, 0b00110, 0b00100, 0, 0b00100],
        b'_' => [0, 0, 0, 0, 0, 0, 0b11111],
        b'=' => [0, 0, 0b11111, 0, 0b11111, 0, 0],
        b'"' => [0b01010, 0b01010, 0, 0, 0, 0, 0],
        b' ' => [0; 7],
        _ => [0b11111, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b11111],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A source with a picture for one letter only, to test the cache and
    /// the fallbacks without a system font.
    struct One;

    impl GlyphRaster for One {
        fn glyph(&self, c: char) -> Option<Glyph> {
            (c == '中').then(|| Glyph {
                width: 2,
                height: 2,
                left: 0,
                top: 2,
                advance: 12,
                alpha: vec![255; 4],
            })
        }
    }

    fn atlas() -> Atlas {
        let a = Dots.atlas(Face::Body, 20);
        Atlas::new(
            a.glyphs.iter().map(|g| (**g).clone()).collect(),
            a.ascent,
            a.descent,
            Some(Arc::new(One)),
        )
    }

    #[test]
    fn dots_cover_ascii_and_measure() {
        let a = Dots.atlas(Face::Body, 20);
        assert_eq!(a.glyphs.len(), 95);
        assert_eq!(a.measure("AB"), 2 * 12);
        assert_eq!(a.height(), 20);
        // A character it has no glyph for is drawn as `?`.
        assert_eq!(a.glyph('\u{e9}').unwrap().alpha, a.glyph('?').unwrap().alpha);
        // Bold is wider.
        assert!(Dots.atlas(Face::Bold, 20).measure("A") > a.measure("A"));
    }

    #[test]
    fn letters_outside_ascii_come_from_the_source_once() {
        let a = atlas();
        let g = a.glyph('中').unwrap();
        assert_eq!((g.width, g.advance), (2, 12));
        assert_eq!(a.measure("中中"), 24);
        // The second look comes from the cache, not the source.
        assert_eq!(a.cache.lock().unwrap().len(), 1);
        assert!(Arc::ptr_eq(&g, &a.glyph('中').unwrap()));
    }

    #[test]
    fn a_letter_the_font_has_not_got_is_a_space_not_a_question_mark() {
        let a = atlas();
        let g = a.glyph('한').unwrap();
        let space = a.glyph(' ').unwrap();
        assert_eq!((g.width, g.advance), (space.width, space.advance));
        // And a source-less atlas answers `?`, as before.
        assert_eq!(
            Dots.atlas(Face::Body, 20).glyph('中').unwrap().alpha,
            Dots.atlas(Face::Body, 20).glyph('?').unwrap().alpha
        );
    }
}
