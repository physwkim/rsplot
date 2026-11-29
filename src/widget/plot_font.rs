//! The font silx's OpenGL backend draws all plot text in: DejaVu Sans 10 pt
//! (`BackendOpenGL.getDefaultFont`, BackendOpenGL.py:1187, which loads matplotlib's
//! `sans-serif` file `DejaVuSans.ttf`). Bundled with its licence under
//! `assets/fonts/` and registered additively into its own named family, so the
//! application's own `FontDefinitions` are never replaced.

use egui::epaint::text::{FontInsert, FontPriority, InsertFontFamily};
use egui::{Context, FontData, FontFamily, FontId};

const FAMILY_NAME: &str = "rsplot-dejavu-sans";
/// Name of the font family drawing Qt-style bold labels (`<b>` in silx's
/// `PositionInfo`, the mask tools). A host that defines this family in its own
/// `FontDefinitions` (its desktop bold font) is used as is; otherwise rsplot
/// registers its bundled DejaVu Sans Bold under it.
pub const BOLD_FAMILY_NAME: &str = "rsplot-bold";
const DEJAVU_SANS_BOLD: &[u8] = include_bytes!("../../assets/fonts/DejaVuSans-Bold.ttf");
pub(crate) const DEJAVU_SANS: &[u8] = include_bytes!("../../assets/fonts/DejaVuSans.ttf");

/// The named family holding DejaVu Sans.
pub(crate) fn family() -> FontFamily {
    FontFamily::Name(FAMILY_NAME.into())
}

/// The named family holding DejaVu Sans Bold (silx's `<b>` labels).
pub(crate) fn bold_family() -> FontFamily {
    FontFamily::Name(BOLD_FAMILY_NAME.into())
}

/// Plot text size: silx's default `QFont` is 10 pt, also for the title.
pub(crate) fn text_px() -> f32 {
    crate::core::items::points_to_px(10.0)
}

/// A DejaVu Sans font of `size` logical pixels.
///
/// egui applies `add_font` at the start of the next pass, and an unknown named
/// family cannot be laid out, so until it is active the proportional family stands
/// in for that one pass and a repaint is requested.
pub(crate) fn font_id(ctx: &Context, size: f32) -> FontId {
    let registered = ctx.fonts(|f| f.families().contains(&family()));
    if registered {
        return FontId::new(size, family());
    }
    let host_bold = ctx.fonts(|f| f.families().contains(&bold_family()));
    let bundled = [
        (FAMILY_NAME, DEJAVU_SANS, family()),
        (BOLD_FAMILY_NAME, DEJAVU_SANS_BOLD, bold_family()),
    ];
    for (name, data, family) in bundled.into_iter().take(if host_bold { 1 } else { 2 }) {
        ctx.add_font(FontInsert::new(
            name,
            FontData::from_static(data),
            vec![InsertFontFamily {
                family,
                priority: FontPriority::Highest,
            }],
        ));
    }
    ctx.request_repaint();
    FontId::proportional(size)
}

/// A DejaVu Sans Bold font of `size` logical pixels, with the same
/// first-pass fallback as [`font_id`].
pub(crate) fn bold_font_id(ctx: &Context, size: f32) -> FontId {
    let regular = font_id(ctx, size);
    if regular.family == family() {
        FontId::new(size, bold_family())
    } else {
        regular
    }
}

mod hinted_extent;

/// How silx rasterised a text: tick labels are mathtext (`$\mathdefault{..}$`,
/// glyph extents unhinted), titles and axis labels plain text (hinted extents).
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Raster {
    Math,
    Plain,
}

/// Rows, fractional, from the top of silx's rasterised text image down to the
/// baseline and to the bottom edge of the ink.
#[derive(Clone, Copy, Debug)]
pub(crate) struct TextRows {
    pub(crate) baseline: f32,
    pub(crate) bottom: f32,
}

/// The [`TextRows`] of `text` in silx's `rasterMathText` image at `em` device
/// pixels (`pt * dpi / 72`) under `dpi`.
///
/// matplotlib lays the text out top-aligned with `linespacing` 1.2: the
/// baseline is `a + (1.2 (MA + MD) - h) / 2` below the top, `MA + MD` being one
/// em for DejaVu Sans. Plain text takes `a`, `h = a + d` from the hinted glyphs;
/// mathtext takes the unhinted glyph extents with `h`, `d` rounded up. FreeType
/// hints at `pt * int(dpi) / 72` ppem: it takes `dpi` as an integer.
pub(crate) fn text_rows(raster: Raster, text: &str, em: f32, dpi: f32) -> TextRows {
    let fs = em * dpi.floor() / dpi;
    let plain = || {
        use hinted_extent::{DESCENT, FIRST_PPEM, TOP};
        let row = usize::try_from(fs.round() as i64 - i64::from(FIRST_PPEM)).ok()?;
        let (top, descent) = TOP.get(row).zip(DESCENT.get(row))?;
        let (mut a, mut d) = (i8::MIN, i8::MIN);
        for c in text.chars().filter(|c| *c != ' ') {
            let col = (c as usize).checked_sub('!' as usize).filter(|&c| c < 94)?;
            a = a.max(top[col]);
            d = d.max(descent[col]);
        }
        (a != i8::MIN).then(|| {
            let (a, d) = (f32::from(a), f32::from(d));
            let baseline = a + (1.2 * em - (a + d)) / 2.0;
            TextRows {
                baseline,
                bottom: baseline + d,
            }
        })
    };
    let math = || {
        // (yMin, yMax) of the glyphs mathtext sets tick labels from.
        let (mut lo, mut hi) = (i16::MAX, i16::MIN);
        for c in text.chars() {
            let (y0, y1) = match c {
                '0' | '3' | '6' | '8' | '9' => (-29, 1520),
                '2' => (0, 1520),
                '5' => (-29, 1493),
                '1' | '4' | '7' | 'E' => (0, 1493),
                '.' => (0, 254),
                '-' | '\u{2212}' => (479, 643),
                '+' => (0, 1284),
                'e' => (-29, 1147),
                _ => (0, 1493),
            };
            lo = lo.min(y0);
            hi = hi.max(y1);
        }
        // FreeType scales font units to 26.6 pixels from a 26.6 ppem.
        let ppem = (fs * 64.0).round();
        let px = |units: i16| (f32::from(units) * ppem / 2048.0).round() / 64.0;
        let h = px(hi);
        let d = px((-lo).max(0));
        let baseline = h + (1.2 * em - h.ceil() - d.ceil()) / 2.0;
        TextRows {
            baseline,
            bottom: baseline,
        }
    };
    match raster {
        Raster::Plain => plain().unwrap_or_else(math),
        Raster::Math => math(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::HeadlessRun;

    fn width(ctx: &Context, font: FontId) -> f32 {
        let mut w = 0.0;
        for _ in 0..3 {
            ctx.run_headless(egui::RawInput::default(), |ui| {
                w = ui
                    .painter()
                    .layout_no_wrap("XXXXXXXX".into(), font.clone(), egui::Color32::BLACK)
                    .size()
                    .x;
            });
        }
        w
    }

    fn settled(ctx: &Context) -> (f32, f32) {
        for _ in 0..3 {
            ctx.run_headless(egui::RawInput::default(), |ui| {
                font_id(ui.ctx(), 12.0);
            });
        }
        (
            width(ctx, bold_font_id(ctx, 12.0)),
            width(ctx, font_id(ctx, 12.0)),
        )
    }

    #[test]
    fn the_bundled_bold_is_registered_when_the_host_defines_none() {
        let ctx = Context::default();
        let (bold, regular) = settled(&ctx);
        assert!(bold > regular + 1.0, "{bold} vs {regular}");
    }

    #[test]
    fn a_host_defined_bold_family_is_used_as_is() {
        let ctx = Context::default();
        let mut defs = egui::FontDefinitions::default();
        defs.font_data.insert(
            "host-bold".into(),
            FontData::from_static(DEJAVU_SANS).into(),
        );
        defs.families
            .insert(bold_family(), vec!["host-bold".into()]);
        ctx.set_fonts(defs);
        // Regular DejaVu stands in for the host's bold: same advance as the
        // plot family, narrower than the bundled DejaVu Bold.
        let (bold, regular) = settled(&ctx);
        assert!((bold - regular).abs() < 0.01, "{bold} vs {regular}");
    }

    /// Baseline row of `rasterMathText("100")` (last ink row + 1, measured on
    /// silx's image) at (dpi, point size), 32 combinations.
    #[test]
    fn the_baseline_row_follows_matplotlib_hinting() {
        let rows = [
            (96.0, 7.0, 10),
            (96.0, 8.0, 11),
            (96.0, 9.0, 12),
            (96.0, 10.0, 13),
            (96.0, 11.0, 15),
            (96.0, 12.0, 16),
            (96.0, 14.0, 19),
            (96.0, 16.0, 21),
            (101.6, 7.0, 10),
            (101.6, 8.0, 11),
            (101.6, 9.0, 13),
            (101.6, 10.0, 14),
            (101.6, 11.0, 15),
            (101.6, 12.0, 17),
            (101.6, 14.0, 20),
            (101.6, 16.0, 22),
            (120.0, 7.0, 12),
            (120.0, 8.0, 13),
            (120.0, 9.0, 15),
            (120.0, 10.0, 16),
            (120.0, 11.0, 18),
            (120.0, 12.0, 20),
            (120.0, 14.0, 23),
            (120.0, 16.0, 26),
            (144.0, 7.0, 14),
            (144.0, 8.0, 16),
            (144.0, 9.0, 18),
            (144.0, 10.0, 20),
            (144.0, 11.0, 22),
            (144.0, 12.0, 24),
            (144.0, 14.0, 27),
            (144.0, 16.0, 31),
        ];
        for (dpi, pt, base) in rows {
            let em = pt / 72.0 * dpi;
            let a = text_rows(Raster::Plain, "100", em, dpi);
            assert_eq!((a.baseline - 1e-3).ceil(), base as f32, "dpi {dpi} pt {pt}");
        }
    }

    /// Bottom edge of `$\mathdefault{1}$` measured from silx's `rasterMathText`.
    #[test]
    fn the_mathtext_baseline_follows_the_unhinted_extents() {
        let edges = [
            (96.0, 7.0, 8.894),
            (96.0, 10.0, 12.722),
            (101.6, 10.0, 13.204),
            (101.6, 16.0, 21.408),
            (144.0, 12.0, 22.910),
            (144.0, 16.0, 30.533),
        ];
        // 120 dpi / 14 pt: the height is 17.01 px unrounded but 17.0 in
        // FreeType's 26.6 units, so mathtext rounds it up to 17 rows, not 18.
        let em = 14.0 / 72.0 * 120.0;
        let b = text_rows(Raster::Math, "1", em, 120.0);
        assert!((b.baseline - 22.5).abs() < 0.02, "{b:?}");
        for (dpi, pt, edge) in edges {
            let em = pt / 72.0 * dpi;
            let got = text_rows(Raster::Math, "1", em, dpi);
            assert!(
                (got.baseline - edge).abs() < 0.02,
                "dpi {dpi} pt {pt}: {got:?} vs {edge}"
            );
        }
        // The `0` of the user's probe: ink rows 2..12 in a 14 row image.
        let zero = text_rows(Raster::Math, "0", 10.0 / 72.0 * 101.6, 101.6);
        assert!((12.85..12.9).contains(&zero.baseline), "{zero:?}");
    }
}
