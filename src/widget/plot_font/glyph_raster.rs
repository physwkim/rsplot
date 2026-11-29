//! The image silx's `rasterMathText` makes of a text, rasterised as
//! matplotlib's `FT2Font` does: each glyph is hinted by FreeType's TrueType
//! interpreter at the whole ppem, set on the 26.6 pen and baseline, and given
//! the exact area coverage FreeType's smooth rasteriser accumulates. egui's own
//! atlas is unhinted, which puts faint ink on rows silx leaves blank.

use std::sync::Arc;

use super::ink_edge::{clipped_area, outline};
use super::{DEJAVU_SANS, Raster, pair_kerning};

/// An 8 bit coverage image, row 0 on top, the same crop silx makes: one blank
/// column before the ink (none if it starts in column 0), one after, and one
/// blank row below.
pub(crate) struct GlyphImage {
    pub(crate) width: usize,
    pub(crate) height: usize,
    pub(crate) coverage: Vec<u8>,
    /// Canvas columns cropped off the left.
    pub(crate) left: usize,
    /// Columns left of the first ink column.
    pub(crate) ink_x: usize,
}

/// The [`GlyphImage`] of `text` at `em` device pixels under `dpi`, its pen
/// starting at `origin` (right of the canvas' left edge, baseline below its
/// top) on the 26.6 grid, as matplotlib's `FT_Set_Transform` delta places an
/// outline after hinting (`ft2font.cpp` `_set_transform`, FreeType
/// `ftobjs.c` `FT_Load_Glyph`). Ink left of or above the canvas is lost.
/// `None` for a character DejaVu Sans lacks, a line break, or a text without
/// ink.
pub(crate) fn glyph_image(
    raster: Raster,
    text: &str,
    em: f32,
    dpi: f32,
    origin: (f64, f64),
) -> Option<Arc<GlyphImage>> {
    use skrifa::MetadataProvider;
    use skrifa::instance::{LocationRef, Size};
    if text.contains('\n') {
        return None;
    }
    let font = skrifa::FontRef::new(DEJAVU_SANS).ok()?;
    let metrics = font.glyph_metrics(Size::unscaled(), LocationRef::default());
    let charmap = font.charmap();
    let fs = f64::from(em * dpi.floor() / dpi);
    let ppem = fs.round();
    let r26 = |v: f64| (v * 64.0 + 0.5).floor() / 64.0;
    let chars: Vec<char> = text
        .chars()
        .map(|c| {
            if raster == Raster::Math && c == '-' {
                '\u{2212}'
            } else {
                c
            }
        })
        .collect();
    let baseline = (origin.1 * 64.0).round() / 64.0;
    let rows = baseline.ceil() as usize + ppem as usize + 2;
    let mut pen = 0.0f64;
    let mut glyphs = Vec::new();
    for (i, &c) in chars.iter().enumerate() {
        let gid = charmap.map(c)?;
        let advance = f64::from(metrics.advance_width(gid)?);
        let kern = chars.get(i + 1).map_or(0.0, |&n| pair_kerning(c, n));
        if c != ' ' {
            glyphs.push((c, ((origin.0 + pen) * 64.0).round() / 64.0));
        }
        pen += match raster {
            Raster::Math => advance * (fs * 64.0).round() / 64.0 / 2048.0,
            Raster::Plain => {
                (r26(advance * ppem / 2048.0) + 0.5).floor() + r26(kern * ppem / 2048.0)
            }
        };
    }
    let cols = (origin.0 + pen).ceil() as usize + ppem as usize;
    let mut sums = vec![0.0f64; rows * cols];
    for (c, dx) in glyphs {
        for contour in outline(c, ppem as u32)?.iter() {
            let moved: Vec<(f64, f64)> = contour
                .iter()
                .map(|&(x, y)| (x + dx, y - baseline))
                .collect();
            let (x0, x1, y0, y1) = moved.iter().fold(
                (f64::MAX, f64::MIN, f64::MAX, f64::MIN),
                |(a, b, c, d), p| (a.min(p.0), b.max(p.0), c.min(p.1), d.max(p.1)),
            );
            let (c0, c1) = (
                x0.floor().max(0.0) as usize,
                (x1.ceil().max(0.0) as usize).min(cols),
            );
            // Cell row r spans y in [-(r + 1), -r].
            let (r0, r1) = (
                (-y1).floor().max(0.0) as usize,
                ((-y0).ceil().max(0.0) as usize).min(rows),
            );
            for r in r0..r1 {
                for col in c0..c1 {
                    sums[r * cols + col] += clipped_area(&moved, col as f64, -(r as f64) - 1.0);
                }
            }
        }
    }
    let cover: Vec<u8> = sums
        .iter()
        .map(|a| ((a.abs() * 256.0).floor()).min(255.0) as u8)
        .collect();
    let inked_rows: Vec<usize> = (0..rows)
        .filter(|&r| cover[r * cols..(r + 1) * cols].iter().any(|&v| v > 0))
        .collect();
    let inked_cols: Vec<usize> = (0..cols)
        .filter(|&c| (0..rows).any(|r| cover[r * cols + c] > 0))
        .collect();
    let (&last_row, &first_col, &last_col) =
        (inked_rows.last()?, inked_cols.first()?, inked_cols.last()?);
    let left = first_col.saturating_sub(1);
    let (width, height) = (last_col + 2 - left, last_row + 2);
    let mut coverage = vec![0u8; width * height];
    for r in 0..height.min(rows) {
        for c in 0..width {
            coverage[r * width + c] = cover[r * cols + left + c];
        }
    }
    Some(Arc::new(GlyphImage {
        width,
        height,
        coverage,
        left,
        ink_x: first_col - left,
    }))
}
