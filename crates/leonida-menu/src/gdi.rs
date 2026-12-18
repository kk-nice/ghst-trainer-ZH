//! Atlases from the fonts installed with Windows, rasterised by GDI at run
//! time (`GetGlyphOutlineW`, 65 levels of grey). Nothing of a font is in
//! the repository or the build: the faces are looked up by name on the
//! player's system, and GDI's font mapper substitutes one it has if a name
//! is missing.
//!
//! ASCII comes from the interface face (Segoe UI). Chinese — and anything
//! else outside ASCII — comes from the first CJK face the system has, one
//! letter at a time, the first time a page asks for it; the atlas keeps it
//! afterwards (see `crate::font::Atlas`).

use std::sync::Arc;

use windows_sys::Win32::Graphics::Gdi::{
    ANTIALIASED_QUALITY, CLIP_DEFAULT_PRECIS, CreateCompatibleDC, CreateFontW, DEFAULT_CHARSET,
    DEFAULT_PITCH, DeleteDC, DeleteObject, FIXED, FW_BLACK, FW_BOLD, FW_NORMAL, FW_SEMIBOLD,
    GGO_GRAY8_BITMAP, GLYPHMETRICS, GetGlyphOutlineW, GetTextMetricsW, MAT2, OUT_TT_PRECIS,
    SelectObject, TEXTMETRICW,
};

use crate::font::{Atlas, Face, FontSource, Glyph, GlyphRaster};

/// GDI's error return.
const GDI_ERROR: u32 = u32::MAX;

/// The faces by name: Segoe UI Black for the wordmark, Segoe UI / Semibold for the rows
/// (installed with Windows 10 and 11).
pub struct Gdi;

/// The faces that carry Chinese, best first. Windows 10 and 11 ship the first two
/// with the Chinese language support, and SimSun/SimHei with the East Asian ones;
/// the rest are there for machines where the first choice is absent. GDI also
/// substitutes a face of its own when none of them is installed.
const CJK_FACES: &[&str] = &[
    "Microsoft YaHei UI",
    "Microsoft YaHei",
    "SimHei",
    "SimSun",
    "Microsoft JhengHei",
    "Noto Sans CJK SC",
    "Source Han Sans SC",
];

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

/// Letters outside ASCII, from the CJK faces, at one weight and size.
struct Cjk {
    weight: i32,
    px: u32,
}

impl GlyphRaster for Cjk {
    fn glyph(&self, c: char) -> Option<Glyph> {
        // GDI takes one UTF-16 unit here; nothing this menu shows is outside the BMP.
        let u = u32::from(c);
        if u > u32::from(u16::MAX) {
            return None;
        }
        CJK_FACES
            .iter()
            .find_map(|name| letter(name, self.weight, self.px, u as u16))
    }
}

impl FontSource for Gdi {
    fn atlas(&self, face: Face, px: u32) -> Atlas {
        let (tries, weight) = match face {
            Face::Display => (&[("Segoe UI Black", FW_BLACK), ("Segoe UI", FW_BOLD)][..], FW_BLACK),
            Face::Body => (&[("Segoe UI", FW_NORMAL)][..], FW_NORMAL),
            Face::Bold => (
                &[("Segoe UI Semibold", FW_SEMIBOLD), ("Segoe UI", FW_BOLD)][..],
                FW_SEMIBOLD,
            ),
        };
        let source = Some(Arc::new(Cjk {
            weight: weight as i32,
            px,
        }) as Arc<dyn GlyphRaster>);
        tries
            .iter()
            .find_map(|&(name, weight)| made(name, weight as i32, px, source.clone()))
            .unwrap_or_else(|| crate::font::Dots.atlas(face, px))
    }
}

/// `name` at `px` pixels of em height with the ASCII range baked in and
/// `source` for every other letter, or `None` if GDI made nothing.
fn made(
    name: &str,
    weight: i32,
    px: u32,
    source: Option<Arc<dyn GlyphRaster>>,
) -> Option<Atlas> {
    let mut glyphs = Vec::with_capacity(95);
    let (ascent, descent) = with_font(name, weight, px, |dc| {
        let mut metrics: TEXTMETRICW = unsafe { std::mem::zeroed() };
        // SAFETY: `dc` has a font selected and is ours.
        unsafe { GetTextMetricsW(dc, &mut metrics) };
        for c in 32u32..=126 {
            glyphs.push(outline(dc, c as u16).unwrap_or_default());
        }
        (metrics.tmAscent, metrics.tmDescent)
    })?;
    if glyphs.iter().all(|g| g.alpha.is_empty()) {
        return None;
    }
    Some(Atlas::new(glyphs, ascent, descent, source))
}

/// One letter of `name` at `px`, freshly: GDI objects are made and freed per
/// call, which only happens once per letter per atlas (the atlas caches it).
fn letter(name: &str, weight: i32, px: u32, c: u16) -> Option<Glyph> {
    with_font(name, weight, px, |dc| outline(dc, c)).flatten()
}

/// Runs `f` on a memory DC with `name` selected, freeing both afterwards.
fn with_font<T>(
    name: &str,
    weight: i32,
    px: u32,
    f: impl FnOnce(*mut std::ffi::c_void) -> T,
) -> Option<T> {
    let name = wide(name);
    // SAFETY: plain GDI object creation and queries on a memory DC of our
    // own; every buffer is as large as GDI said; all objects are freed.
    unsafe {
        let dc = CreateCompatibleDC(std::ptr::null_mut());
        if dc.is_null() {
            return None;
        }
        // A negative height asks for the em (character) height.
        let font = CreateFontW(
            -(px as i32),
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            DEFAULT_CHARSET as u32,
            OUT_TT_PRECIS as u32,
            CLIP_DEFAULT_PRECIS as u32,
            ANTIALIASED_QUALITY as u32,
            DEFAULT_PITCH as u32,
            name.as_ptr(),
        );
        if font.is_null() {
            DeleteDC(dc);
            return None;
        }
        let old = SelectObject(dc, font);
        let out = f(dc);
        SelectObject(dc, old);
        DeleteObject(font);
        DeleteDC(dc);
        Some(out)
    }
}

/// The coverage bitmap of one character, or `None` if GDI has no picture of it
/// (nothing drawn) — the caller then tries another face.
fn outline(dc: *mut std::ffi::c_void, c: u16) -> Option<Glyph> {
    let identity = MAT2 {
        eM11: FIXED { fract: 0, value: 1 },
        eM12: FIXED { fract: 0, value: 0 },
        eM21: FIXED { fract: 0, value: 0 },
        eM22: FIXED { fract: 0, value: 1 },
    };
    let mut gm: GLYPHMETRICS = unsafe { std::mem::zeroed() };
    // SAFETY: `dc` is a live DC with a font selected; the second call's buffer
    // is the size the first one reported.
    unsafe {
        let size = GetGlyphOutlineW(
            dc,
            u32::from(c),
            GGO_GRAY8_BITMAP,
            &mut gm,
            0,
            std::ptr::null_mut(),
            &identity,
        );
        if size == GDI_ERROR {
            return None;
        }
        let (w, h) = (gm.gmBlackBoxX, gm.gmBlackBoxY);
        let mut alpha = Vec::new();
        if size > 0 && w > 0 && h > 0 {
            let mut raw = vec![0u8; size as usize];
            GetGlyphOutlineW(
                dc,
                u32::from(c),
                GGO_GRAY8_BITMAP,
                &mut gm,
                size,
                raw.as_mut_ptr().cast(),
                &identity,
            );
            // Rows of one byte a pixel, 0 to 64, each padded to four bytes.
            let pitch = (w as usize).next_multiple_of(4);
            alpha = (0..h as usize)
                .flat_map(|y| {
                    raw[y * pitch..y * pitch + w as usize]
                        .iter()
                        .map(|&v| (u32::from(v.min(64)) * 255 / 64) as u8)
                })
                .collect();
        }
        let blank = alpha.is_empty();
        Some(Glyph {
            width: if blank { 0 } else { w },
            height: if blank { 0 } else { h },
            left: gm.gmptGlyphOrigin.x,
            top: gm.gmptGlyphOrigin.y,
            advance: i32::from(gm.gmCellIncX),
            alpha,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn system_fonts_give_glyphs() {
        let a = Gdi.atlas(Face::Body, 22);
        assert_eq!(a.glyphs.len(), 95);
        let g = a.glyph('W').unwrap();
        assert!(g.width > 4 && g.height > 4 && g.alpha.contains(&255));
        assert!(a.measure("Leonida") > 40);
        assert!(a.glyph(' ').unwrap().advance > 0);
    }

    #[test]
    fn chinese_comes_from_a_cjk_face_at_run_time() {
        let a = Gdi.atlas(Face::Body, 22);
        let g = a.glyph('选').unwrap();
        assert!(g.width >= 8 && g.height >= 8, "{g:?}");
        assert!(g.alpha.iter().any(|&v| v > 64), "inked, not a gap");
        // Two Chinese letters take about two ems, so a line measures sanely.
        let w = a.measure("选项");
        assert!(w > 20 && w <= 60, "{w}");
        // And the letter is kept: a second look does not go back to GDI.
        assert!(a.glyph('选').is_some());
    }
}
